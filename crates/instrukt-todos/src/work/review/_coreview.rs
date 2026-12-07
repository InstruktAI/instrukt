//! Forge-backed pull-request co-review observation and reviewer CLI operations
//! (`project/instrukt/spec/feature/work/review-conversation`,
//! `project/instrukt/spec/feature/work/github-apps`):
//! - shared PR co-review observation across todo and automatic PRs
//! - `instrukt review read --pull <n> [--comment <key>]`
//! - `instrukt review reply --pull <n> [--comment <key>] --body <text> [--ask-owner]`
//! - `instrukt review owner-approve --pull <n> --head <sha> (--comment <key> | --carry-from <prior-head>)`
//!
//! All GitHub REST/GraphQL reads/writes, Git queries, screening calls, and
//! runtime presence checks run strictly outside `state/writer.lock`.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use instrukt_core::config::{Configuration, LlmAdmission, REVIEW_ROLE, inspect_global_screening};
use instrukt_core::github::Bot;
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug, RoleName, SessionRef, TodoSlug};
use instrukt_outside::CallerWait;
use instrukt_runner::events::CoreviewSurface;
use instrukt_runner::review::{PresenceAnswer, SessionPresence};
use instrukt_runner::validators::{COREVIEW_PREFIX, RequestValidators};
use instrukt_screening::{SafeOutcome, is_safe};
use jiff::Timestamp;
use serde_json::{Value, json};

use super::_coreview_store::{
    self, GateCause, OwnerApprovalRecord, OwnerApprovalSourceKind, PullHeadRecord, ReviewGateRecord,
};
use super::{_store, ReviewError, ReviewProject, Verdict, evidence, refused};
use crate::evidence::{Actor, BuildVerdict, StampFact};
use crate::work::_apps::GitHubAccess;
use crate::work::_github::{GitHub, GitHubError};
use crate::work::_github_surfaces::{
    CollaboratorRole, CommentKey, CommentWriter, ConditionalList, FetchedComment, ThreadRef,
    compare_entry_timestamps, entry_timestamp,
};
use crate::work::_mentions::{
    ContextTrust, RawContextComment, SelectedContextWindow, WriterClass, classify_context_trust,
    classify_writers, format_collaborators_only_reply, mentions_handle, select_context_window,
    strip_html_comments,
};
use crate::work::_mentions_db::compare_cursor_tuple;
use crate::work::_store::Store as WorkStore;

/// One open pull request inspected by shared co-review observation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedPull {
    pub pull_number: u64,
    pub head: CommitSha,
    pub base: CommitSha,
    pub todo_id: Option<String>,
    pub todo_slug: Option<TodoSlug>,
    pub target_reviewer: Option<SessionRef>,
}

/// Coordinates-only wake item handed to the runner for event emission. Never
/// carries raw GitHub comment text (`review-conversation`, What reaches the
/// reviewer).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingCoreviewInput {
    pub pull_request: u64,
    pub head: CommitSha,
    pub base: CommitSha,
    pub todo_slug: Option<TodoSlug>,
    pub comment_key: String,
    pub surface_kind: CoreviewSurface,
    pub thread_key: String,
    pub diff_path: Option<String>,
    pub diff_line: Option<u64>,
    pub target_reviewer: SessionRef,
    pub effective_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PostWakeItem {
    Completed {
        comment_key: String,
        effective_at: String,
    },
    Waking {
        comment_key: String,
        effective_at: String,
    },
}

/// Waking-safe surface state kept in memory until runner confirms handover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingCoreviewSurface {
    pull_request: u64,
    surface_kind: CoreviewSurface,
    validator_key: String,
    fetched_since: Option<String>,
    candidate_etag: Option<String>,
    incomplete: bool,
    multi_page: bool,
    held_back: bool,
    post_waking: Vec<PostWakeItem>,
}

/// Output of one shared co-review observation pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CoreviewObservation {
    pub wakes: Vec<PendingCoreviewInput>,
    pub pending_surfaces: Vec<PendingCoreviewSurface>,
}

/// One prior context entry returned by `instrukt review read`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadContextEntry {
    Comment {
        comment_key: String,
        comment_url: String,
        author_login: String,
        is_instrukt: bool,
        created_at: String,
        body: String,
    },
    Withheld {
        comment_key: String,
        comment_url: String,
        author_login: String,
    },
}

/// One admitted co-review item returned by `instrukt review read`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadCoreviewItem {
    pub comment_key: String,
    pub comment_url: String,
    pub surface_kind: CoreviewSurface,
    pub thread_key: String,
    pub diff_path: Option<String>,
    pub diff_line: Option<u64>,
    pub review_state: Option<String>,
    pub author_login: String,
    pub writers: Vec<String>,
    pub owners_only: bool,
    pub created_at: String,
    pub stripped_body: String,
    pub omitted_context_count: usize,
    pub context: Vec<ReadContextEntry>,
}

/// Complete output of `instrukt review read`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewReadResult {
    pub pull_request: u64,
    pub head: CommitSha,
    pub base: CommitSha,
    pub pr_author: String,
    pub owner_gated: bool,
    pub owner_approved_on_head: bool,
    pub items: Vec<ReadCoreviewItem>,
}

/// Request for `instrukt review reply`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewReplyRequest {
    pub pull_request: u64,
    pub comment: Option<String>,
    pub body: String,
    pub ask_owner: bool,
    pub caller: Option<SessionRef>,
    pub caller_role: Option<RoleName>,
}

/// Outcome of `instrukt review reply`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewReplyOutcome {
    pub comment_id: u64,
    pub comment_key: String,
    pub comment_url: String,
    pub owner_gate_recorded: bool,
}

/// How `instrukt review owner-approve` establishes the owner's approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnerApproveMode {
    Comment(String),
    CarryFrom(String),
}

/// Request for `instrukt review owner-approve`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerApproveRequest {
    pub pull_request: u64,
    pub head: String,
    pub mode: OwnerApproveMode,
    pub caller: Option<SessionRef>,
    pub caller_role: Option<RoleName>,
}

struct SurfaceItem {
    key: CommentKey,
    thread_key: String,
    thread_ref: ThreadRef,
    in_reply_to_id: Option<u64>,
    pull_request_review_id: Option<u64>,
    diff_path: Option<String>,
    diff_line: Option<u64>,
    review_state: Option<String>,
    review_commit_id: Option<String>,
    node_id: String,
    html_url: String,
    body: String,
    author_login: String,
    created_at: String,
    effective_at: String,
}

struct SurfaceFetch {
    items: Vec<SurfaceItem>,
    raw_json: Vec<Value>,
    etag: Option<String>,
    multi_page: bool,
    incomplete: bool,
}

struct PullMeta {
    head: CommitSha,
    base: CommitSha,
    author_login: String,
}

pub(super) fn coreview_validator_key(pull_request: u64, surface_kind: CoreviewSurface) -> String {
    format!("{COREVIEW_PREFIX}{pull_request}:{surface_kind}")
}

fn coreview_scope_key(surface_kind: CoreviewSurface) -> String {
    format!("surface:{surface_kind}")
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

fn owner_actor_json(login: &str) -> String {
    json!({ "login": login }).to_string()
}

fn parse_comment_key(raw_key: &str) -> Result<CommentKey, ReviewError> {
    CommentKey::parse(raw_key).ok_or_else(|| {
        refused(format!(
            "invalid `--comment` key `{raw_key}`; expected `issue-comment:<id>`, `pr-review:<id>`, or `pr-review-comment:<id>`"
        ))
    })
}

struct CoreviewContext {
    repository: String,
    owner_approval_setting: bool,
    configured_approvers: Vec<String>,
    reviewer_bot: Bot,
    reviewer_slug: String,
    configured_app_logins: Vec<String>,
}

impl CoreviewContext {
    fn load(
        home: &Home,
        project: &ReviewProject,
        access: &GitHubAccess,
    ) -> Result<Self, ReviewError> {
        let config = Configuration::load(home, Some(&project.root))
            .map_err(|err| refused(err.to_string()))?;
        let repository = config
            .github_repository()
            .map_err(|err| refused(err.to_string()))?
            .ok_or_else(|| refused("this project has no `github.repository` configured"))?
            .to_owned();
        let owner_approval_setting = config
            .review_owner_approval()
            .map_err(|err| refused(err.to_string()))?;
        let configured_approvers = config
            .github_approvers()
            .map_err(|err| refused(err.to_string()))?
            .into_iter()
            .map(str::to_owned)
            .collect();
        let reviewer_bot = access
            .review_identities()
            .map_err(|err| refused(err.to_string()))?
            .reviewer;
        let reviewer_slug = access
            .author_app_slug(Some(REVIEW_ROLE))
            .map_err(|err| refused(err.to_string()))?;
        let configured_app_logins = access
            .configured_app_logins()
            .map_err(|err| refused(err.to_string()))?;
        Ok(Self {
            repository,
            owner_approval_setting,
            configured_approvers,
            reviewer_bot,
            reviewer_slug,
            configured_app_logins,
        })
    }
}

fn parse_pull_commits(value: &Value) -> Option<(CommitSha, CommitSha)> {
    let head = CommitSha::parse(value["head"]["sha"].as_str()?).ok()?;
    let base = CommitSha::parse(value["base"]["sha"].as_str()?).ok()?;
    Some((head, base))
}

fn fetch_pull_meta(gh: &GitHub, pull_request: u64) -> Result<PullMeta, ReviewError> {
    let value = gh
        .read(&format!("/pulls/{pull_request}"))
        .map_err(|err| refused(err.to_string()))?;
    let (head, base) = parse_pull_commits(&value).ok_or_else(|| {
        refused(format!(
            "pull request #{pull_request} missing valid head or base SHA"
        ))
    })?;
    let author_login = value["user"]["login"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| refused(format!("pull request #{pull_request} missing user.login")))?
        .to_owned();
    Ok(PullMeta {
        head,
        base,
        author_login,
    })
}

/// Fetches `(head, base)` for an open pull request; returns `Ok(None)` if the
/// pull request is closed or merged.
pub(crate) fn fetch_open_pull_commits(
    gh: &GitHub,
    pull_request: u64,
) -> Result<Option<(CommitSha, CommitSha)>, ReviewError> {
    let value = gh
        .read(&format!("/pulls/{pull_request}"))
        .map_err(|err| refused(err.to_string()))?;
    if value["state"].as_str() != Some("open") {
        return Ok(None);
    }
    Ok(parse_pull_commits(&value))
}

fn decode_surface_item(
    surface_kind: CoreviewSurface,
    pull_request: u64,
    value: &Value,
) -> Option<SurfaceItem> {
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
        CoreviewSurface::PrIssueComments => Some(SurfaceItem {
            key: CommentKey::IssueComment(id),
            thread_key: format!("pr:{pull_request}"),
            thread_ref: ThreadRef::PullConversation(pull_request),
            in_reply_to_id: None,
            pull_request_review_id: None,
            diff_path: None,
            diff_line: None,
            review_state: None,
            review_commit_id: None,
            node_id,
            html_url,
            body,
            author_login,
            created_at,
            effective_at,
        }),
        CoreviewSurface::PrReviews => Some(SurfaceItem {
            key: CommentKey::PrReview(id),
            thread_key: format!("pr:{pull_request}"),
            thread_ref: ThreadRef::PullConversation(pull_request),
            in_reply_to_id: None,
            pull_request_review_id: None,
            diff_path: None,
            diff_line: None,
            review_state: value["state"].as_str().map(str::to_owned),
            review_commit_id: value["commit_id"].as_str().map(str::to_owned),
            node_id,
            html_url,
            body,
            author_login,
            created_at,
            effective_at,
        }),
        CoreviewSurface::PrReviewComments => {
            let in_reply_to_id = value["in_reply_to_id"].as_u64();
            let top_level = in_reply_to_id.unwrap_or(id);
            Some(SurfaceItem {
                key: CommentKey::PrReviewComment(id),
                thread_key: format!("pr-thread:{pull_request}:{top_level}"),
                thread_ref: ThreadRef::PullReviewThread {
                    pr_number: pull_request,
                    top_level_comment_id: top_level,
                },
                in_reply_to_id,
                pull_request_review_id: value["pull_request_review_id"].as_u64(),
                diff_path: value["path"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                diff_line: value["line"]
                    .as_u64()
                    .or_else(|| value["original_line"].as_u64()),
                review_state: None,
                review_commit_id: value["commit_id"].as_str().map(str::to_owned),
                node_id,
                html_url,
                body,
                author_login,
                created_at,
                effective_at,
            })
        }
    }
}

fn fetch_surface(
    gh: &GitHub,
    surface_kind: CoreviewSurface,
    pull_request: u64,
    etag: Option<&str>,
    since: Option<&str>,
) -> Result<Option<SurfaceFetch>, GitHubError> {
    let response = match surface_kind {
        CoreviewSurface::PrIssueComments => {
            gh.list_issue_comments_conditional(pull_request, etag, since)?
        }
        CoreviewSurface::PrReviews => gh.list_pr_reviews_conditional(pull_request, etag)?,
        CoreviewSurface::PrReviewComments => {
            gh.list_pr_review_comments_conditional(pull_request, etag, since)?
        }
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
    let mut parsed: Vec<SurfaceItem> = items
        .iter()
        .filter_map(|item| decode_surface_item(surface_kind, pull_request, item))
        .collect();
    if surface_kind == CoreviewSurface::PrReviews && !parsed.is_empty() {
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

fn root_authored_by_reviewer(
    gh: &GitHub,
    reviewer_bot: &Bot,
    root_id: u64,
    raw_items: &[Value],
    root_cache: &mut BTreeMap<u64, bool>,
) -> Result<bool, GitHubError> {
    if let Some(&cached) = root_cache.get(&root_id) {
        return Ok(cached);
    }
    if let Some(found) = raw_items.iter().find(|v| v["id"].as_u64() == Some(root_id)) {
        let matched = reviewer_bot.matches(&found["user"]);
        root_cache.insert(root_id, matched);
        return Ok(matched);
    }
    let root = gh.read(&format!("/pulls/comments/{root_id}"))?;
    let matched = reviewer_bot.matches(&root["user"]);
    root_cache.insert(root_id, matched);
    Ok(matched)
}

/// Whether `item` addresses the independent reviewer under `review-conversation`:
/// - mentions `@<reviewer_slug>` after HTML-comment stripping,
/// - is a native PR review (`CommentKey::PrReview`),
/// - is an inline diff comment (`CommentKey::PrReviewComment` with no
///   `in_reply_to_id`, part of a PR review, or in a thread started by `reviewer_bot`).
struct AddressedCheck<'a> {
    gh: &'a GitHub,
    reviewer_bot: &'a Bot,
    reviewer_slug: &'a str,
    key: CommentKey,
    in_reply_to_id: Option<u64>,
    pull_request_review_id: Option<u64>,
    stripped_body: &'a str,
    raw_items: &'a [Value],
}

fn addressed_to_reviewer(
    check: &AddressedCheck<'_>,
    root_cache: &mut BTreeMap<u64, bool>,
) -> Result<bool, GitHubError> {
    if mentions_handle(check.stripped_body, check.reviewer_slug) {
        return Ok(true);
    }
    match check.key {
        CommentKey::IssueComment(_) => Ok(false),
        CommentKey::PrReview(_) => Ok(true),
        CommentKey::PrReviewComment(_) => {
            if check.in_reply_to_id.is_none() || check.pull_request_review_id.is_some() {
                return Ok(true);
            }
            if let Some(root_id) = check.in_reply_to_id {
                return root_authored_by_reviewer(
                    check.gh,
                    check.reviewer_bot,
                    root_id,
                    check.raw_items,
                    root_cache,
                );
            }
            Ok(false)
        }
    }
}

fn is_addressed_to_reviewer(
    gh: &GitHub,
    reviewer_bot: &Bot,
    reviewer_slug: &str,
    item: &SurfaceItem,
    stripped_body: &str,
    raw_items: &[Value],
    root_cache: &mut BTreeMap<u64, bool>,
) -> Result<bool, GitHubError> {
    addressed_to_reviewer(
        &AddressedCheck {
            gh,
            reviewer_bot,
            reviewer_slug,
            key: item.key,
            in_reply_to_id: item.in_reply_to_id,
            pull_request_review_id: item.pull_request_review_id,
            stripped_body,
            raw_items,
        },
        root_cache,
    )
}

fn is_fetched_addressed_to_reviewer(
    gh: &GitHub,
    reviewer_bot: &Bot,
    reviewer_slug: &str,
    fetched: &FetchedComment,
    stripped_body: &str,
) -> Result<bool, GitHubError> {
    let mut cache = BTreeMap::new();
    addressed_to_reviewer(
        &AddressedCheck {
            gh,
            reviewer_bot,
            reviewer_slug,
            key: fetched.key,
            in_reply_to_id: fetched.in_reply_to_id,
            pull_request_review_id: fetched.pull_request_review_id,
            stripped_body,
            raw_items: &[],
        },
        &mut cache,
    )
}

/// Public entry point for shared co-review observation using work's
/// [`GitHubAccess`] boundary (`Operation::ReviewObserve`).
pub fn observe_pull_coreview_for_project(
    home: &Home,
    project: &ReviewProject,
    access: &GitHubAccess,
    pulls: &[ObservedPull],
    now: Timestamp,
    clock: &dyn Fn() -> Timestamp,
) -> Result<CoreviewObservation, ReviewError> {
    if pulls.is_empty() {
        return Ok(CoreviewObservation::default());
    }
    let ctx = CoreviewContext::load(home, project, access)?;
    let project_bot = access
        .project_bot()
        .map_err(|err| refused(err.to_string()))?;
    let gh = access
        .review_observe_client(&ctx.repository, clock)
        .map_err(|err| refused(err.to_string()))?;
    observe_pull_coreview(&CoreviewObserveRequest {
        home,
        project,
        gh: &gh,
        project_bot: &project_bot,
        reviewer_bot: &ctx.reviewer_bot,
        reviewer_slug: &ctx.reviewer_slug,
        configured_app_logins: &ctx.configured_app_logins,
        configured_approvers: &ctx.configured_approvers,
        pulls,
        now,
    })
}

/// Inputs for one shared pull-request co-review observation pass.
pub(crate) struct CoreviewObserveRequest<'a> {
    pub home: &'a Home,
    pub project: &'a ReviewProject,
    pub gh: &'a GitHub,
    pub project_bot: &'a Bot,
    pub reviewer_bot: &'a Bot,
    pub reviewer_slug: &'a str,
    pub configured_app_logins: &'a [String],
    pub configured_approvers: &'a [String],
    pub pulls: &'a [ObservedPull],
    pub now: Timestamp,
}

/// Shared pull-request co-review observation called from both todo PR inbound
/// reflection and automatic-PR review observation (`pull-request-review`,
/// Observing pull-request co-review input).
///
/// Runs all GitHub HTTP/GraphQL I/O strictly outside `state/writer.lock`, then
/// commits `review_pull_heads`, `review_gates`, `review_owner_approvals`,
/// Phase 1 completed `review_input_cursors`, and `coreview:*` validators in
/// one short local WAL transaction. Pull requests whose head has already
/// reached the canonical branch are skipped (`review-conversation`).
pub(crate) fn observe_pull_coreview(
    req: &CoreviewObserveRequest<'_>,
) -> Result<CoreviewObservation, ReviewError> {
    let CoreviewObserveRequest {
        home,
        project: project_repo,
        gh,
        project_bot,
        reviewer_bot,
        reviewer_slug,
        configured_app_logins,
        configured_approvers,
        pulls,
        now,
    } = *req;
    let project = &project_repo.slug;
    let mut out = CoreviewObservation::default();
    if pulls.is_empty() {
        return Ok(out);
    }
    let canonical = match project_repo.canonical() {
        Ok(canonical) => Some(canonical),
        Err(error) => {
            tracing::warn!(
                event = "coreview_observe_canonical_unavailable",
                project = %project,
                error = %error
            );
            None
        }
    };
    let validators = RequestValidators::for_home(home);

    let mut role_cache: BTreeMap<String, CollaboratorRole> = BTreeMap::new();
    let mut issue_comments_cache: BTreeMap<u64, Vec<Value>> = BTreeMap::new();
    let mut posted_notices: BTreeSet<(u64, String)> = BTreeSet::new();

    let mut heads_to_record: Vec<PullHeadRecord> = Vec::with_capacity(pulls.len());
    let mut gates_to_record: Vec<ReviewGateRecord> = Vec::new();
    let mut approvals_to_record: Vec<OwnerApprovalRecord> = Vec::new();
    let mut cursors_to_advance: Vec<(u64, String, String, String)> = Vec::new();
    let mut validator_updates: BTreeMap<String, Option<String>> = BTreeMap::new();

    for pull in pulls {
        if let Some(canonical) = canonical.as_deref() {
            match project_repo.holds(&pull.head) {
                Ok(true) => match project_repo.contains(pull.head.as_str(), canonical) {
                    Ok(true) => continue,
                    Ok(false) => {}
                    Err(error) => {
                        tracing::warn!(
                            event = "coreview_observe_ancestry_failed",
                            project = %project,
                            pull = pull.pull_number,
                            head = %pull.head,
                            error = %error
                        );
                    }
                },
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(
                        event = "coreview_observe_ancestry_failed",
                        project = %project,
                        pull = pull.pull_number,
                        head = %pull.head,
                        error = %error
                    );
                }
            }
        }
        heads_to_record.push(PullHeadRecord {
            pull_request: pull.pull_number,
            head_commit: pull.head.clone(),
            todo_id: pull.todo_id.clone(),
            observed_at: now,
        });
        let mut root_cache: BTreeMap<u64, bool> = BTreeMap::new();

        for surface_kind in CoreviewSurface::ALL {
            let scope_key = coreview_scope_key(surface_kind);
            let validator_key = coreview_validator_key(pull.pull_number, surface_kind);
            let active_cursor = match _store::reader(home)? {
                Some(conn) => _coreview_store::load_input_cursor(
                    &conn,
                    project,
                    pull.pull_number,
                    &scope_key,
                )?,
                None => None,
            };
            let stored_etag = validators
                .get_etag(project, &validator_key)
                .map_err(|err| refused(err.to_string()))?;
            let fetched_since = if surface_kind == CoreviewSurface::PrReviews {
                None
            } else {
                active_cursor.as_ref().map(|c| c.last_comment_at.clone())
            };

            let fetched = match fetch_surface(
                gh,
                surface_kind,
                pull.pull_number,
                stored_etag.as_deref(),
                fetched_since.as_deref(),
            ) {
                Ok(None) => continue,
                Ok(Some(res)) => res,
                Err(err) => {
                    tracing::warn!(
                        event = "coreview_surface_fetch_failed",
                        project = %project,
                        pull = pull.pull_number,
                        surface = surface_kind.as_str(),
                        error = %err
                    );
                    validator_updates.insert(validator_key, None);
                    continue;
                }
            };

            if surface_kind == CoreviewSurface::PrIssueComments
                && fetched_since.is_none()
                && !fetched.incomplete
            {
                issue_comments_cache.insert(pull.pull_number, fetched.raw_json.clone());
            }

            let mut items = fetched.items;
            items.sort_by(|a, b| {
                compare_entry_timestamps(&a.effective_at, &b.effective_at)
                    .then_with(|| a.key.cmp(&b.key))
            });
            let new_items: Vec<SurfaceItem> = match &active_cursor {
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

            let mut held_back = fetched.incomplete;
            let mut saw_waking = false;
            let mut phase1_contiguous: Option<(String, String)> = None;
            let mut post_waking: Vec<PostWakeItem> = Vec::new();

            for raw in new_items {
                let comment_key = raw.key.to_string();
                let effective_at = raw.effective_at.clone();
                let mut record_completed = |key: String, at: String| {
                    if !fetched.incomplete {
                        if !saw_waking {
                            phase1_contiguous = Some((key, at));
                        } else {
                            post_waking.push(PostWakeItem::Completed {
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
                let addressed = match is_addressed_to_reviewer(
                    gh,
                    reviewer_bot,
                    reviewer_slug,
                    &raw,
                    &stripped_body,
                    &fetched.raw_json,
                    &mut root_cache,
                ) {
                    Ok(v) => v,
                    Err(err) => {
                        tracing::warn!(
                            event = "coreview_thread_root_lookup_failed",
                            project = %project,
                            pull = pull.pull_number,
                            comment_key = %comment_key,
                            error = %err
                        );
                        held_back = true;
                        break;
                    }
                };
                if !addressed {
                    record_completed(comment_key, effective_at);
                    continue;
                }

                let writers = match gh.fetch_comment_writers(&raw.node_id) {
                    Ok(writers) => writers,
                    Err(GitHubError::IncompleteOrDeletedEditor { .. }) => Vec::new(),
                    Err(err) => {
                        tracing::warn!(
                            event = "coreview_writers_lookup_failed",
                            project = %project,
                            pull = pull.pull_number,
                            comment_key = %comment_key,
                            error = %err
                        );
                        held_back = true;
                        break;
                    }
                };
                if let Err(err) = ensure_roles(gh, &writers, &mut role_cache) {
                    tracing::warn!(
                        event = "coreview_role_lookup_failed",
                        project = %project,
                        pull = pull.pull_number,
                        comment_key = %comment_key,
                        error = %err
                    );
                    held_back = true;
                    break;
                }

                match classify_writers(&writers, &role_cache, configured_approvers) {
                    WriterClass::Bot => {
                        record_completed(comment_key, effective_at);
                    }
                    WriterClass::NonCollaborator => {
                        let expected_body = format_collaborators_only_reply(&raw.author_login);
                        let notice_id =
                            (pull.pull_number, expected_body.trim().to_ascii_lowercase());
                        let already_present = if posted_notices.contains(&notice_id) {
                            Ok(true)
                        } else {
                            let comments = match issue_comments_cache.entry(pull.pull_number) {
                                std::collections::btree_map::Entry::Occupied(entry) => {
                                    Ok(entry.into_mut())
                                }
                                std::collections::btree_map::Entry::Vacant(slot) => gh
                                    .list(&format!("/issues/{}/comments", pull.pull_number))
                                    .map(|list| slot.insert(list)),
                            };
                            comments.map(|list| {
                                list.iter().any(|c| {
                                    project_bot.matches(&c["user"])
                                        && c["body"].as_str().is_some_and(|b| {
                                            b.trim().eq_ignore_ascii_case(expected_body.trim())
                                        })
                                })
                            })
                        };
                        match already_present {
                            Ok(true) => {
                                record_completed(comment_key, effective_at);
                            }
                            Ok(false) => {
                                if let Err(err) = gh.post(
                                    &format!("/issues/{}/comments", pull.pull_number),
                                    &json!({ "body": expected_body }),
                                ) {
                                    tracing::warn!(
                                        event = "coreview_non_collaborator_reply_failed",
                                        project = %project,
                                        pull = pull.pull_number,
                                        error = %err
                                    );
                                    held_back = true;
                                    break;
                                }
                                posted_notices.insert(notice_id);
                                record_completed(comment_key, effective_at);
                            }
                            Err(err) => {
                                tracing::warn!(
                                    event = "coreview_notice_check_failed",
                                    project = %project,
                                    pull = pull.pull_number,
                                    error = %err
                                );
                                held_back = true;
                                break;
                            }
                        }
                    }
                    WriterClass::TrustedCollaborator { owners_only } => {
                        let trimmed_body = stripped_body.trim();
                        let is_native_approved = matches!(raw.key, CommentKey::PrReview(_))
                            && raw.review_state.as_deref() == Some("APPROVED");
                        let is_native_changes = matches!(raw.key, CommentKey::PrReview(_))
                            && raw.review_state.as_deref() == Some("CHANGES_REQUESTED");
                        let is_empty_review_shell = matches!(raw.key, CommentKey::PrReview(_))
                            && trimmed_body.is_empty()
                            && !is_native_changes;

                        if owners_only && is_native_approved {
                            let approved_head = raw
                                .review_commit_id
                                .as_deref()
                                .and_then(|s| CommitSha::parse(s).ok())
                                .unwrap_or_else(|| pull.head.clone());
                            let writer_logins: Vec<String> = if writers.is_empty() {
                                vec![raw.author_login.clone()]
                            } else {
                                writers.iter().map(|w| w.login.clone()).collect()
                            };
                            approvals_to_record.push(OwnerApprovalRecord {
                                pull_request: pull.pull_number,
                                head_commit: approved_head.clone(),
                                owner_actor: owner_actor_json(&raw.author_login),
                                source_kind: OwnerApprovalSourceKind::NativeReview,
                                source_ref: comment_key.clone(),
                                source_url: raw.html_url.clone(),
                                writers: writer_logins,
                                decision_words: trimmed_body.to_owned(),
                                carried_from_head: None,
                                carried_by_session: None,
                                recorded_at: now,
                            });
                            gates_to_record.push(ReviewGateRecord {
                                pull_request: pull.pull_number,
                                cause: GateCause::OwnerInvolved,
                                asked_by: None,
                                owner_actor: Some(owner_actor_json(&raw.author_login)),
                                source_ref: comment_key.clone(),
                                head_commit: approved_head,
                                involved_at: now,
                                todo_id: pull.todo_id.clone(),
                            });
                            if trimmed_body.is_empty() {
                                record_completed(comment_key, effective_at);
                                continue;
                            }
                        } else if is_empty_review_shell {
                            // Empty COMMENTED or non-owner APPROVED review shell: inline comments
                            // wake on `pr_review_comments`.
                            record_completed(comment_key, effective_at);
                            continue;
                        } else if owners_only {
                            gates_to_record.push(ReviewGateRecord {
                                pull_request: pull.pull_number,
                                cause: GateCause::OwnerInvolved,
                                asked_by: None,
                                owner_actor: Some(owner_actor_json(&raw.author_login)),
                                source_ref: comment_key.clone(),
                                head_commit: pull.head.clone(),
                                involved_at: now,
                                todo_id: pull.todo_id.clone(),
                            });
                        }

                        // Waking co-review input. Hold cursor before this item if no reviewer
                        // session exists yet for the head so it wakes as soon as one binds.
                        let Some(target_reviewer) = pull.target_reviewer.clone() else {
                            held_back = true;
                            break;
                        };
                        saw_waking = true;
                        post_waking.push(PostWakeItem::Waking {
                            comment_key: comment_key.clone(),
                            effective_at: effective_at.clone(),
                        });
                        out.wakes.push(PendingCoreviewInput {
                            pull_request: pull.pull_number,
                            head: pull.head.clone(),
                            base: pull.base.clone(),
                            todo_slug: pull.todo_slug.clone(),
                            comment_key,
                            surface_kind,
                            thread_key: raw.thread_key,
                            diff_path: raw.diff_path,
                            diff_line: raw.diff_line,
                            target_reviewer,
                            effective_at,
                        });
                    }
                }
            }

            let phase1_last_at = phase1_contiguous.as_ref().map(|(_, at)| at.clone());
            if !fetched.incomplete
                && let Some((last_key, last_at)) = phase1_contiguous
            {
                cursors_to_advance.push((pull.pull_number, scope_key, last_key, last_at));
            }

            if !saw_waking && !fetched.incomplete && !held_back && !fetched.multi_page {
                let since_advanced = surface_kind != CoreviewSurface::PrReviews
                    && cursor_at_changed(&fetched_since, phase1_last_at.as_deref());
                let put_etag = if since_advanced {
                    None
                } else {
                    fetched.etag.clone()
                };
                validator_updates.insert(validator_key, put_etag);
            } else {
                validator_updates.insert(validator_key.clone(), None);
                if saw_waking {
                    out.pending_surfaces.push(PendingCoreviewSurface {
                        pull_request: pull.pull_number,
                        surface_kind,
                        validator_key,
                        fetched_since,
                        candidate_etag: fetched.etag,
                        incomplete: fetched.incomplete,
                        multi_page: fetched.multi_page,
                        held_back,
                        post_waking,
                    });
                }
            }
        }
    }

    if !heads_to_record.is_empty()
        || !gates_to_record.is_empty()
        || !approvals_to_record.is_empty()
        || !cursors_to_advance.is_empty()
        || !validator_updates.is_empty()
    {
        let mut db = _store::open(home)?;
        db.write(|tx| {
            for head in &heads_to_record {
                _coreview_store::upsert_pull_head(tx, project, head)?;
            }
            for gate in &gates_to_record {
                _coreview_store::upsert_gate(tx, project, gate)?;
            }
            for approval in &approvals_to_record {
                _coreview_store::upsert_owner_approval(tx, project, approval)?;
            }
            for (pr, scope_key, key, at) in &cursors_to_advance {
                _coreview_store::advance_input_cursor(tx, project, *pr, scope_key, key, at)?;
            }
            for (key, etag) in &validator_updates {
                match etag {
                    Some(etag) => RequestValidators::put_etag_in_tx(tx, project, key, etag)
                        .map_err(|err| refused(err.to_string()))?,
                    None => RequestValidators::delete_in_tx(tx, project, key)
                        .map_err(|err| refused(err.to_string()))?,
                }
            }
            Ok::<_, ReviewError>(())
        })?;
    }

    Ok(out)
}

/// Advances `review_input_cursors` contiguously and finalizes `coreview:*`
/// validators once the runner has confirmed handover for waking items.
pub fn confirm_coreview_handovers(
    home: &Home,
    project: &ProjectSlug,
    pending_surfaces: &[PendingCoreviewSurface],
    confirmed: &BTreeSet<(u64, CoreviewSurface, String)>,
) -> Result<(), ReviewError> {
    if pending_surfaces.is_empty() {
        return Ok(());
    }
    let mut cursors: Vec<(u64, String, String, String)> = Vec::new();
    let mut etags: BTreeMap<String, Option<String>> = BTreeMap::new();

    for surface in pending_surfaces {
        if surface.incomplete {
            etags.insert(surface.validator_key.clone(), None);
            continue;
        }
        let mut last: Option<(String, String)> = None;
        let mut all_confirmed = !surface.held_back;
        for item in &surface.post_waking {
            match item {
                PostWakeItem::Completed {
                    comment_key,
                    effective_at,
                } => {
                    last = Some((comment_key.clone(), effective_at.clone()));
                }
                PostWakeItem::Waking {
                    comment_key,
                    effective_at,
                } => {
                    let key = (
                        surface.pull_request,
                        surface.surface_kind,
                        comment_key.clone(),
                    );
                    if confirmed.contains(&key) {
                        last = Some((comment_key.clone(), effective_at.clone()));
                    } else {
                        all_confirmed = false;
                        break;
                    }
                }
            }
        }
        let last_at = last.as_ref().map(|(_, at)| at.clone());
        if let Some((last_key, last_at)) = last {
            cursors.push((
                surface.pull_request,
                coreview_scope_key(surface.surface_kind),
                last_key,
                last_at,
            ));
        }
        let put_etag = if all_confirmed && !surface.multi_page {
            let since_advanced = surface.surface_kind != CoreviewSurface::PrReviews
                && cursor_at_changed(&surface.fetched_since, last_at.as_deref());
            if since_advanced {
                None
            } else {
                surface.candidate_etag.clone()
            }
        } else {
            None
        };
        etags.insert(surface.validator_key.clone(), put_etag);
    }

    let mut db = _store::open(home)?;
    db.write(|tx| {
        for (pr, scope_key, key, at) in &cursors {
            _coreview_store::advance_input_cursor(tx, project, *pr, scope_key, key, at)?;
        }
        for (key, etag) in &etags {
            match etag {
                Some(etag) => RequestValidators::put_etag_in_tx(tx, project, key, etag)
                    .map_err(|err| refused(err.to_string()))?,
                None => RequestValidators::delete_in_tx(tx, project, key)
                    .map_err(|err| refused(err.to_string()))?,
            }
        }
        Ok::<_, ReviewError>(())
    })
}

struct ContextAssembly<'a> {
    gh: &'a GitHub,
    configured_app_logins: &'a [String],
    screening_admission: &'a LlmAdmission,
    screening_gate: &'a instrukt_outside::Gate,
}

fn assemble_and_screen_context(
    cx: &ContextAssembly<'_>,
    thread_ref: &ThreadRef,
    trigger_key: &CommentKey,
    trigger_created_at: &str,
    role_cache: &mut BTreeMap<String, CollaboratorRole>,
) -> Result<(usize, Vec<ReadContextEntry>), ReviewError> {
    let ContextAssembly {
        gh,
        configured_app_logins,
        screening_admission,
        screening_gate,
    } = *cx;
    let raw_thread = gh
        .fetch_thread_comments(thread_ref)
        .map_err(|err| refused(err.to_string()))?;
    let trigger_key_str = trigger_key.to_string();
    let trigger_present = raw_thread.iter().any(|(k, _)| k == trigger_key);
    let mut chronological: Vec<RawContextComment> = Vec::with_capacity(raw_thread.len());

    for (key, entry) in &raw_thread {
        let comment_key = key.to_string();
        let created_at = entry_timestamp(entry).to_owned();
        if comment_key == trigger_key_str {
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
            && !trigger_created_at.is_empty()
            && compare_entry_timestamps(&created_at, trigger_created_at).is_ge()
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
                    ensure_roles(gh, &writers, role_cache)
                        .map_err(|err| refused(err.to_string()))?;
                    classify_context_trust(&writers, role_cache, configured_app_logins)
                }
                Err(GitHubError::IncompleteOrDeletedEditor { .. }) => ContextTrust::Outside,
                Err(err) => return Err(refused(err.to_string())),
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

    let window: SelectedContextWindow =
        select_context_window(chronological, None, &trigger_key_str, trigger_created_at);
    let mut entries = Vec::with_capacity(window.comments.len());
    for comment in &window.comments {
        match comment.trust {
            ContextTrust::Direct => entries.push(ReadContextEntry::Comment {
                comment_key: comment.comment_key.clone(),
                comment_url: comment.comment_url.clone(),
                author_login: comment.author_login.clone(),
                is_instrukt: comment.is_instrukt,
                created_at: comment.created_at.clone(),
                body: comment.stripped_body.clone(),
            }),
            ContextTrust::Outside => {
                match is_safe(
                    screening_admission,
                    &comment.stripped_body,
                    screening_gate,
                    CallerWait::Within(Duration::ZERO),
                    &|| false,
                ) {
                    Ok(SafeOutcome::Safe) => entries.push(ReadContextEntry::Comment {
                        comment_key: comment.comment_key.clone(),
                        comment_url: comment.comment_url.clone(),
                        author_login: comment.author_login.clone(),
                        is_instrukt: comment.is_instrukt,
                        created_at: comment.created_at.clone(),
                        body: comment.stripped_body.clone(),
                    }),
                    Ok(SafeOutcome::Unsafe { .. }) => entries.push(ReadContextEntry::Withheld {
                        comment_key: comment.comment_key.clone(),
                        comment_url: comment.comment_url.clone(),
                        author_login: comment.author_login.clone(),
                    }),
                    Ok(SafeOutcome::Waiting(_))
                    | Ok(SafeOutcome::Refused(_))
                    | Ok(SafeOutcome::Stopped)
                    | Err(_) => {
                        return Err(refused(
                            "outside context comment could not be safety-screened; failing closed until global llm.screening is available",
                        ));
                    }
                }
            }
        }
    }
    Ok((window.omitted_count, entries))
}

/// Live read-only fetch of admitted co-review input on `pull_request`
/// (`instrukt review read --pull <n> [--comment <key>]`). Writes zero state.
pub fn read_review_inputs(
    home: &Home,
    project: &ReviewProject,
    access: &GitHubAccess,
    pull_request: u64,
    comment_key_raw: Option<&str>,
    clock: &dyn Fn() -> Timestamp,
) -> Result<ReviewReadResult, ReviewError> {
    let ctx = CoreviewContext::load(home, project, access)?;
    let gh = access
        .review_read_client(&ctx.repository, clock)
        .map_err(|err| refused(err.to_string()))?;

    let pr = fetch_pull_meta(&gh, pull_request)?;
    let (owner_gated, approved_heads) = _coreview_store::pull_owner_gate_facts(
        home,
        &project.slug,
        pull_request,
        ctx.owner_approval_setting,
    )?;
    let owner_approved_on_head = approved_heads.contains(&pr.head);

    let screening_admission =
        inspect_global_screening(home).map_err(|err| refused(err.to_string()))?;
    let screening_gate = access.gate().map_err(|err| refused(err.to_string()))?;
    let context_cx = ContextAssembly {
        gh: &gh,
        configured_app_logins: &ctx.configured_app_logins,
        screening_admission: &screening_admission,
        screening_gate: &screening_gate,
    };
    let mut role_cache: BTreeMap<String, CollaboratorRole> = BTreeMap::new();
    let mut items = Vec::new();

    if let Some(raw_key) = comment_key_raw {
        let key = parse_comment_key(raw_key)?;
        let fetched = gh
            .fetch_comment_by_key(key, None, Some(pull_request))
            .map_err(|err| refused(err.to_string()))?;
        let stripped_body = strip_html_comments(&fetched.body);
        let addressed = is_fetched_addressed_to_reviewer(
            &gh,
            &ctx.reviewer_bot,
            &ctx.reviewer_slug,
            &fetched,
            &stripped_body,
        )
        .map_err(|err| refused(err.to_string()))?;
        if !addressed {
            return Err(refused(format!(
                "`{key}` on pull request #{pull_request} does not address the independent reviewer"
            )));
        }
        let writers = gh
            .fetch_comment_writers(&fetched.node_id)
            .map_err(|err| refused(err.to_string()))?;
        ensure_roles(&gh, &writers, &mut role_cache).map_err(|err| refused(err.to_string()))?;
        let owners_only = match classify_writers(&writers, &role_cache, &ctx.configured_approvers) {
            WriterClass::TrustedCollaborator { owners_only } => owners_only,
            WriterClass::Bot => {
                return Err(refused(format!(
                    "`{key}` was written or edited by a bot account and is excluded from co-review"
                )));
            }
            WriterClass::NonCollaborator => {
                return Err(refused(format!(
                    "`{key}` was written or edited by a person without repository write access and is not admitted for co-review"
                )));
            }
        };
        let (surface_kind, thread_ref) = match key {
            CommentKey::IssueComment(_) => (
                CoreviewSurface::PrIssueComments,
                ThreadRef::PullConversation(pull_request),
            ),
            CommentKey::PrReview(_) => (
                CoreviewSurface::PrReviews,
                ThreadRef::PullConversation(pull_request),
            ),
            CommentKey::PrReviewComment(_) => (
                CoreviewSurface::PrReviewComments,
                ThreadRef::PullReviewThread {
                    pr_number: pull_request,
                    top_level_comment_id: fetched.top_level_comment_id.unwrap_or_else(|| key.id()),
                },
            ),
        };
        let (omitted_context_count, context) = assemble_and_screen_context(
            &context_cx,
            &thread_ref,
            &key,
            &fetched.created_at,
            &mut role_cache,
        )?;
        items.push(ReadCoreviewItem {
            comment_key: key.to_string(),
            comment_url: fetched.html_url,
            surface_kind,
            thread_key: fetched.thread_key,
            diff_path: fetched.diff_path,
            diff_line: fetched.diff_line,
            review_state: fetched.review_state,
            author_login: fetched.author_login,
            writers: writers.into_iter().map(|w| w.login).collect(),
            owners_only,
            created_at: fetched.created_at,
            stripped_body,
            omitted_context_count,
            context,
        });
    } else {
        let mut root_cache: BTreeMap<u64, bool> = BTreeMap::new();
        for surface_kind in CoreviewSurface::ALL {
            let scope_key = coreview_scope_key(surface_kind);
            let cursor = match _store::reader(home)? {
                Some(conn) => _coreview_store::load_input_cursor(
                    &conn,
                    &project.slug,
                    pull_request,
                    &scope_key,
                )?,
                None => None,
            };
            let Some(mut fetched) = fetch_surface(&gh, surface_kind, pull_request, None, None)
                .map_err(|err| refused(err.to_string()))?
            else {
                continue;
            };
            fetched.items.sort_by(|a, b| {
                compare_entry_timestamps(&a.effective_at, &b.effective_at)
                    .then_with(|| a.key.cmp(&b.key))
            });
            for raw in fetched.items {
                if let Some(cursor) = &cursor
                    && compare_cursor_tuple(
                        &raw.effective_at,
                        &raw.key.to_string(),
                        &cursor.last_comment_at,
                        &cursor.last_comment_key,
                    ) != Ordering::Greater
                {
                    continue;
                }
                if ctx
                    .configured_app_logins
                    .iter()
                    .any(|login| login.eq_ignore_ascii_case(&raw.author_login))
                {
                    continue;
                }
                let stripped_body = strip_html_comments(&raw.body);
                if !is_addressed_to_reviewer(
                    &gh,
                    &ctx.reviewer_bot,
                    &ctx.reviewer_slug,
                    &raw,
                    &stripped_body,
                    &fetched.raw_json,
                    &mut root_cache,
                )
                .map_err(|err| refused(err.to_string()))?
                {
                    continue;
                }
                if matches!(raw.key, CommentKey::PrReview(_))
                    && stripped_body.trim().is_empty()
                    && raw.review_state.as_deref() != Some("CHANGES_REQUESTED")
                {
                    continue;
                }
                let writers = match gh.fetch_comment_writers(&raw.node_id) {
                    Ok(writers) => writers,
                    Err(GitHubError::IncompleteOrDeletedEditor { .. }) => continue,
                    Err(err) => return Err(refused(err.to_string())),
                };
                ensure_roles(&gh, &writers, &mut role_cache)
                    .map_err(|err| refused(err.to_string()))?;
                let WriterClass::TrustedCollaborator { owners_only } =
                    classify_writers(&writers, &role_cache, &ctx.configured_approvers)
                else {
                    continue;
                };
                let (omitted_context_count, context) = assemble_and_screen_context(
                    &context_cx,
                    &raw.thread_ref,
                    &raw.key,
                    &raw.created_at,
                    &mut role_cache,
                )?;
                items.push(ReadCoreviewItem {
                    comment_key: raw.key.to_string(),
                    comment_url: raw.html_url,
                    surface_kind,
                    thread_key: raw.thread_key,
                    diff_path: raw.diff_path,
                    diff_line: raw.diff_line,
                    review_state: raw.review_state,
                    author_login: raw.author_login,
                    writers: writers.into_iter().map(|w| w.login).collect(),
                    owners_only,
                    created_at: raw.created_at,
                    stripped_body,
                    omitted_context_count,
                    context,
                });
            }
        }
    }

    Ok(ReviewReadResult {
        pull_request,
        head: pr.head,
        base: pr.base,
        pr_author: pr.author_login,
        owner_gated,
        owner_approved_on_head,
        items,
    })
}

/// Checks the shared reviewer caller-admission invariants for `review reply`
/// and `review owner-approve`:
/// 1. Resolved native session.
/// 2. Resolved assigned role whose configured GitHub App selects the reviewer
///    App (refusing non-reviewer roles regardless of role class).
/// 3. Independence from the PR's commits and (for a todo PR) the todo's
///    claimant, driver, and commit writers.
/// 4. Revision order via `SessionPresence` when a verdict already stands on
///    `head`.
struct CallerAdmission<'a> {
    home: &'a Home,
    project: &'a ReviewProject,
    access: &'a GitHubAccess,
    pull_request: u64,
    head: &'a CommitSha,
    caller: Option<&'a SessionRef>,
    caller_role: Option<&'a RoleName>,
    presence: &'a dyn SessionPresence,
}

fn admit_reviewer_caller(
    req: &CallerAdmission<'_>,
) -> Result<(SessionRef, RoleName, Option<String>), ReviewError> {
    let CallerAdmission {
        home,
        project,
        access,
        pull_request,
        head,
        caller,
        caller_role,
        presence,
    } = *req;
    let Some(caller) = caller else {
        return Err(refused(
            "no native session resolves for this caller; run this from an active reviewing session",
        ));
    };
    let Some(role) = caller_role else {
        return Err(refused(
            "this session has no recorded reviewer assignment; only an assigned reviewer role selecting the configured reviewer App may run this command",
        ));
    };
    let selects_reviewer = access
        .role_selects_reviewer(role.as_str())
        .map_err(|err| refused(err.to_string()))?;
    if !selects_reviewer {
        return Err(refused(format!(
            "role `{role}` does not select the configured reviewer GitHub App; only reviewer roles are admitted regardless of role class"
        )));
    }

    // Check commit-trailer independence when the repository holds `head`.
    if project.holds(head)? {
        let canonical = project.canonical()?;
        let merge_base = project.merge_base(head.as_str(), &canonical)?;
        let commits = match merge_base.as_ref() {
            Some(base) => project.sessions_in(base, head)?,
            None => vec![(head.clone(), project.sessions_of(head)?)],
        };
        let caller_text = caller.to_string();
        let authored: Vec<String> = commits
            .iter()
            .filter(|(_, sessions)| sessions.contains(&caller_text))
            .map(|(sha, _)| sha.to_string())
            .collect();
        if !authored.is_empty() {
            return Err(refused(format!(
                "session {caller} authored pull-request commits {}; an independent reviewer session is required",
                authored.join(", ")
            )));
        }
    }

    // Check linked todo independence + build_review standing verdict.
    let linked_todo = _coreview_store::todo_id_for_pull(home, &project.slug, pull_request)?;
    let mut prior_reviewer: Option<SessionRef> = None;
    let mut todo_id_out: Option<String> = None;
    if let Some((todo_id, _)) = linked_todo {
        todo_id_out = Some(todo_id.clone());
        let store = WorkStore::new(home, &project.slug);
        let items = store
            .items()
            .map_err(|err| ReviewError::Record(err.to_string()))?;
        if let Some(item) = items
            .into_iter()
            .find(|it| it.record.id.as_str() == todo_id)
        {
            crate::workflow::require_independent(
                &item.record,
                &project.root,
                head,
                &Actor::Session(caller.clone()),
            )
            .map_err(|err| refused(err.to_string()))?;
            if let Some(last_build_verdict) = item.record.stamps.iter().rev().find(
                |s| matches!(&s.fact, StampFact::BuildVerdict { target, .. } if target == head),
            ) && let Actor::Session(session) = &last_build_verdict.actor
            {
                prior_reviewer = Some(session.clone());
            }
        }
    }
    if prior_reviewer.is_none()
        && let Some(current) = evidence(home, &project.slug, head)?.current()
    {
        prior_reviewer = Some(current.reviewer.clone());
    }

    if let Some(prior) = prior_reviewer
        && &prior != caller
    {
        match presence.presence(&prior.to_string()) {
            PresenceAnswer::NotHeld => {}
            PresenceAnswer::Held => {
                return Err(refused(format!(
                    "head {head} is held by recording reviewer session {prior}, which is still held by the runtime; only that session may reply or record owner approval"
                )));
            }
            PresenceAnswer::CannotSay => {
                return Err(refused(format!(
                    "cannot confirm whether prior reviewer session {prior} is absent; failing closed on revision order"
                )));
            }
        }
    }

    Ok((caller.clone(), role.clone(), todo_id_out))
}

/// Posts a reviewer reply in-thread (or an owner question with `--ask-owner`)
/// as the configured reviewer App (`Operation::ReviewReply`) outside
/// `state/writer.lock`, and records `review_gates` (`owner_asked`) when
/// `--ask-owner` is set.
pub fn reply_review(
    home: &Home,
    project: &ReviewProject,
    access: &GitHubAccess,
    request: &ReviewReplyRequest,
    presence: &dyn SessionPresence,
    clock: &dyn Fn() -> Timestamp,
) -> Result<ReviewReplyOutcome, ReviewError> {
    let trimmed_body = request.body.trim();
    if trimmed_body.is_empty() {
        return Err(refused("reply `--body` must not be empty"));
    }
    if request.comment.is_none() && !request.ask_owner {
        return Err(refused(
            "`--comment <comment-key>` is required unless `--ask-owner` is set",
        ));
    }

    let ctx = CoreviewContext::load(home, project, access)?;
    let read_gh = access
        .review_read_client(&ctx.repository, clock)
        .map_err(|err| refused(err.to_string()))?;
    let pr = fetch_pull_meta(&read_gh, request.pull_request)?;

    let (caller, role, todo_id) = admit_reviewer_caller(&CallerAdmission {
        home,
        project,
        access,
        pull_request: request.pull_request,
        head: &pr.head,
        caller: request.caller.as_ref(),
        caller_role: request.caller_role.as_ref(),
        presence,
    })?;

    let target_comment = if let Some(raw_key) = request.comment.as_deref() {
        let key = parse_comment_key(raw_key)?;
        let fetched = read_gh
            .fetch_comment_by_key(key, None, Some(request.pull_request))
            .map_err(|err| refused(err.to_string()))?;
        if fetched.author_is_bot {
            return Err(refused(format!(
                "`{key}` was authored by a bot account and is not an admitted co-review target"
            )));
        }
        let stripped = strip_html_comments(&fetched.body);
        if !is_fetched_addressed_to_reviewer(
            &read_gh,
            &ctx.reviewer_bot,
            &ctx.reviewer_slug,
            &fetched,
            &stripped,
        )
        .map_err(|err| refused(err.to_string()))?
        {
            return Err(refused(format!(
                "`{key}` on pull request #{} is not an addressed co-review item or thread",
                request.pull_request
            )));
        }
        Some(fetched)
    } else {
        None
    };

    let reply_gh = access
        .review_reply_client(&ctx.repository, role.as_str(), clock)
        .map_err(|err| refused(err.to_string()))?;
    let (posted, is_inline) = match target_comment.as_ref() {
        Some(fetched) if matches!(fetched.key, CommentKey::PrReviewComment(_)) => {
            let top_level = fetched
                .top_level_comment_id
                .unwrap_or_else(|| fetched.key.id());
            let value = reply_gh
                .post_pr_review_comment_reply(request.pull_request, top_level, trimmed_body)
                .map_err(|err| refused(err.to_string()))?;
            (value, true)
        }
        _ => {
            let value = reply_gh
                .post(
                    &format!("/issues/{}/comments", request.pull_request),
                    &json!({ "body": trimmed_body }),
                )
                .map_err(|err| refused(err.to_string()))?;
            (value, false)
        }
    };

    let comment_id = posted["id"]
        .as_u64()
        .ok_or_else(|| refused("GitHub reply response did not include a numeric comment `id`"))?;
    let comment_key = if is_inline {
        CommentKey::PrReviewComment(comment_id).to_string()
    } else {
        CommentKey::IssueComment(comment_id).to_string()
    };
    let comment_url = posted["html_url"]
        .as_str()
        .filter(|u| !u.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            format!(
                "https://github.com/{}/pull/{}#issuecomment-{comment_id}",
                ctx.repository, request.pull_request
            )
        });

    if request.ask_owner {
        let now = clock();
        let gate = ReviewGateRecord {
            pull_request: request.pull_request,
            cause: GateCause::OwnerAsked,
            asked_by: Some(caller),
            owner_actor: None,
            source_ref: comment_key.clone(),
            head_commit: pr.head.clone(),
            involved_at: now,
            todo_id: todo_id.clone(),
        };
        let head_rec = PullHeadRecord {
            pull_request: request.pull_request,
            head_commit: pr.head,
            todo_id,
            observed_at: now,
        };
        let mut db = _store::open(home)?;
        db.write(|tx| {
            _coreview_store::upsert_gate(tx, &project.slug, &gate)?;
            _coreview_store::upsert_pull_head(tx, &project.slug, &head_rec)?;
            Ok::<_, ReviewError>(())
        })?;
    }

    Ok(ReviewReplyOutcome {
        comment_id,
        comment_key,
        comment_url,
        owner_gate_recorded: request.ask_owner,
    })
}

/// Records an owner's verbal approval on their own pull request (`--comment`)
/// or carries an existing owner approval from a prior head (`--carry-from`)
/// into `review_owner_approvals` (`instrukt review owner-approve`).
pub fn record_owner_approval(
    home: &Home,
    project: &ReviewProject,
    access: &GitHubAccess,
    request: &OwnerApproveRequest,
    presence: &dyn SessionPresence,
    clock: &dyn Fn() -> Timestamp,
) -> Result<OwnerApprovalRecord, ReviewError> {
    let head = CommitSha::parse(&request.head).map_err(|_| {
        refused(format!(
            "`{}` is not a valid 40-character commit id",
            request.head
        ))
    })?;
    if project.holds(&head)? {
        let canonical = project.canonical()?;
        if project.contains(head.as_str(), &canonical)? {
            return Err(refused(format!(
                "canonical branch {canonical} already contains {head}; owner approval applies only before a head reaches the canonical branch"
            )));
        }
    }

    let (caller, _role, todo_id) = admit_reviewer_caller(&CallerAdmission {
        home,
        project,
        access,
        pull_request: request.pull_request,
        head: &head,
        caller: request.caller.as_ref(),
        caller_role: request.caller_role.as_ref(),
        presence,
    })?;

    match &request.mode {
        OwnerApproveMode::Comment(raw_key) => {
            let key = parse_comment_key(raw_key)?;
            let ctx = CoreviewContext::load(home, project, access)?;
            let read_gh = access
                .review_read_client(&ctx.repository, clock)
                .map_err(|err| refused(err.to_string()))?;

            let pr = fetch_pull_meta(&read_gh, request.pull_request)?;
            let fetched = read_gh
                .fetch_comment_by_key(key, None, Some(request.pull_request))
                .map_err(|err| refused(err.to_string()))?;
            let stripped = strip_html_comments(&fetched.body);
            let decision_words = stripped.trim().to_owned();
            if decision_words.is_empty() {
                return Err(refused(format!(
                    "comment `{key}` has no visible approval text after stripping HTML comments"
                )));
            }
            if !is_fetched_addressed_to_reviewer(
                &read_gh,
                &ctx.reviewer_bot,
                &ctx.reviewer_slug,
                &fetched,
                &stripped,
            )
            .map_err(|err| refused(err.to_string()))?
            {
                return Err(refused(format!(
                    "`{key}` on pull request #{} did not address the independent reviewer",
                    request.pull_request
                )));
            }
            if !fetched.author_login.eq_ignore_ascii_case(&pr.author_login) {
                return Err(refused(format!(
                    "verbal owner approval via `--comment` is admitted only on a pull request authored by the approving owner (`{}` authored PR #{}, not `{}`); other owners approve with a native GitHub approving review",
                    pr.author_login, request.pull_request, fetched.author_login
                )));
            }
            let writers = read_gh
                .fetch_comment_writers(&fetched.node_id)
                .map_err(|err| refused(err.to_string()))?;
            let mut role_cache = BTreeMap::new();
            ensure_roles(&read_gh, &writers, &mut role_cache)
                .map_err(|err| refused(err.to_string()))?;
            match classify_writers(&writers, &role_cache, &ctx.configured_approvers) {
                WriterClass::TrustedCollaborator { owners_only: true } => {}
                WriterClass::TrustedCollaborator { owners_only: false } => {
                    return Err(refused(format!(
                        "`{key}` was written or edited by a non-owner collaborator; owner approval requires every writer to be a project owner"
                    )));
                }
                WriterClass::Bot => {
                    return Err(refused(format!(
                        "`{key}` was written or edited by a bot account; owner approval requires human owners only"
                    )));
                }
                WriterClass::NonCollaborator => {
                    return Err(refused(format!(
                        "`{key}` was written or edited by a non-collaborator; owner approval refused"
                    )));
                }
            }

            let now = clock();
            let approval = OwnerApprovalRecord {
                pull_request: request.pull_request,
                head_commit: head.clone(),
                owner_actor: owner_actor_json(&fetched.author_login),
                source_kind: OwnerApprovalSourceKind::CommentWords,
                source_ref: key.to_string(),
                source_url: fetched.html_url,
                writers: writers.into_iter().map(|w| w.login).collect(),
                decision_words,
                carried_from_head: None,
                carried_by_session: None,
                recorded_at: now,
            };
            let gate = ReviewGateRecord {
                pull_request: request.pull_request,
                cause: GateCause::OwnerInvolved,
                asked_by: None,
                owner_actor: Some(approval.owner_actor.clone()),
                source_ref: approval.source_ref.clone(),
                head_commit: head.clone(),
                involved_at: now,
                todo_id: todo_id.clone(),
            };
            let head_rec = PullHeadRecord {
                pull_request: request.pull_request,
                head_commit: head,
                todo_id,
                observed_at: now,
            };
            let mut db = _store::open(home)?;
            db.write(|tx| {
                _coreview_store::upsert_owner_approval(tx, &project.slug, &approval)?;
                _coreview_store::upsert_gate(tx, &project.slug, &gate)?;
                _coreview_store::upsert_pull_head(tx, &project.slug, &head_rec)?;
                Ok::<_, ReviewError>(())
            })?;
            Ok(approval)
        }
        OwnerApproveMode::CarryFrom(raw_prior) => {
            let prior_head = CommitSha::parse(raw_prior).map_err(|_| {
                refused(format!(
                    "`{raw_prior}` is not a valid 40-character prior head commit id"
                ))
            })?;
            // Carrying requires a current approving verdict on `head`.
            let head_approved =
                head_holds_current_approval(home, &project.slug, &head, todo_id.as_deref())?;
            if !head_approved {
                return Err(refused(format!(
                    "carrying an owner approval to {head} requires a current approving verdict on {head} first"
                )));
            }
            let prior = match _store::reader(home)? {
                Some(conn) => _coreview_store::load_owner_approval(
                    &conn,
                    &project.slug,
                    request.pull_request,
                    &prior_head,
                )?,
                None => None,
            }
            .ok_or_else(|| {
                refused(format!(
                    "pull request #{} holds no recorded owner approval on prior head {prior_head}",
                    request.pull_request
                ))
            })?;
            let now = clock();
            let carried = OwnerApprovalRecord {
                pull_request: request.pull_request,
                head_commit: head.clone(),
                owner_actor: prior.owner_actor,
                source_kind: OwnerApprovalSourceKind::Carried,
                source_ref: prior.source_ref,
                source_url: prior.source_url,
                writers: prior.writers,
                decision_words: prior.decision_words,
                carried_from_head: Some(prior_head),
                carried_by_session: Some(caller),
                recorded_at: now,
            };
            let head_rec = PullHeadRecord {
                pull_request: request.pull_request,
                head_commit: head,
                todo_id,
                observed_at: now,
            };
            let mut db = _store::open(home)?;
            db.write(|tx| {
                _coreview_store::upsert_owner_approval(tx, &project.slug, &carried)?;
                _coreview_store::upsert_pull_head(tx, &project.slug, &head_rec)?;
                Ok::<_, ReviewError>(())
            })?;
            Ok(carried)
        }
    }
}

fn head_holds_current_approval(
    home: &Home,
    project: &ProjectSlug,
    head: &CommitSha,
    todo_id: Option<&str>,
) -> Result<bool, ReviewError> {
    if evidence(home, project, head)?
        .current()
        .is_some_and(|v| v.verdict == Verdict::Approve)
    {
        return Ok(true);
    }
    if let Some(todo_id) = todo_id {
        let store = WorkStore::new(home, project);
        let items = store
            .items()
            .map_err(|err| ReviewError::Record(err.to_string()))?;
        if let Some(item) = items
            .into_iter()
            .find(|it| it.record.id.as_str() == todo_id)
            && let Some(last) = item.record.stamps.iter().rev().find(
                |s| matches!(&s.fact, StampFact::BuildVerdict { target, .. } if target == head),
            )
            && matches!(
                last.fact,
                StampFact::BuildVerdict {
                    verdict: BuildVerdict::Approve,
                    ..
                }
            )
        {
            return Ok(true);
        }
    }
    Ok(false)
}
