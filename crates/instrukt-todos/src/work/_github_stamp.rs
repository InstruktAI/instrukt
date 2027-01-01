//! Command-boundary GitHub mention operations for `work`:
//! - `instrukt todo reply <slug> --comment <comment-key> --body <text>`
//! - `instrukt todo stamp <slug> --prd-approved|--task-approved|--request-changes <prd|task> --github-comment <comment-key> [--digest <prefix>]`
//! - Fail-closed turn-origin guard blocking `--by human` and `--carry-from`
//!   during active or unobservable GitHub-mention turns (directly or from a
//!   child binding).
//!
//! All runtime provenance queries, GitHub REST/GraphQL reads/writes, and
//! `state/instrukt.db` reads happen outside `state/writer.lock`.

use std::collections::BTreeMap;

use instrukt_core::config::{Configuration, TODO_OWNER_ROLE};
use instrukt_core::github::{self, ResolveError};
use instrukt_core::ids::{SessionRef, TodoSlug};
use instrukt_core::publication::EvalFingerprint;
use instrukt_runner::github_mention::{
    TurnProvenance, check_session_provenance, is_mention_handed_over,
};
use instrukt_runner::interfaces::{ProjectRef, RefreshedMention};
use instrukt_runner::state::StateError;
use jiff::Timestamp;
use serde_json::json;

use super::_error::WorkError;
use super::_github::{GitHub, GitHubError};
use super::_github_surfaces::{CollaboratorRole, CommentKey, CommentWriter, FetchedComment};
use super::_mentions::{WriterClass, classify_writers, mentions_handle, strip_html_comments};
use super::_model::TodoRecord;
use super::_ops::Outcome;
use super::_session::Session;
use super::_stamps::approval_target;
use super::_store::Store;
use super::Work;
use crate::evidence::{
    Actor, ApprovalGate, ApprovedBy, ContentDigest, ModelProvenance, StampFact, StampRecord,
    TodoStatus,
};

/// Result of posting an orchestrator reply via `instrukt todo reply`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GitHubReplyOutcome {
    pub comment_url: String,
    pub comment_id: u64,
}

/// Gate decision recorded from a live-verified owner GitHub mention.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitHubDecisionKind {
    Approve(ApprovalGate),
    RequestChanges(ApprovalGate),
}

impl GitHubDecisionKind {
    fn gate(self) -> ApprovalGate {
        match self {
            Self::Approve(gate) | Self::RequestChanges(gate) => gate,
        }
    }
}

/// Parameters for `instrukt todo stamp <slug> ... --github-comment <comment-key>`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GitHubCommentStampRequest {
    pub kind: GitHubDecisionKind,
    pub comment_key: String,
    pub digest_prefix: Option<String>,
    pub comment_digest_prefix: Option<String>,
}

struct VerifiedOwnerComment {
    fetched: FetchedComment,
    stripped_body: String,
    writers: Vec<CommentWriter>,
}

impl Work {
    /// Posts an orchestrator reply as the configured author GitHub App
    /// (`Operation::Author`) to a live-verified comment or review belonging to
    /// `slug`'s reflected issue or linked pull request.
    ///
    /// Runs completely outside `state/writer.lock`.
    pub fn reply_to_github_comment(
        &self,
        project: &ProjectRef,
        slug: &TodoSlug,
        comment_key_raw: &str,
        body: &str,
    ) -> Result<GitHubReplyOutcome, WorkError> {
        if let Some(home) = self.elsewhere(project, slug)? {
            return home.reply(comment_key_raw, body);
        }
        let trimmed_body = body.trim();
        if trimmed_body.is_empty() {
            return Err(WorkError::refused("reply `--body` must not be empty"));
        }
        let key = CommentKey::parse(comment_key_raw).ok_or_else(|| {
            WorkError::refused(format!(
                "invalid `--comment` key `{comment_key_raw}`; expected `issue-comment:<id>`, `pr-review:<id>`, or `pr-review-comment:<id>`"
            ))
        })?;

        let config = Configuration::load(&self.home, Some(&project.root))?;
        let repository = self.github_repository(project, &config)?;
        let caller = self.acting(&config)?.ok_or_else(|| {
            WorkError::refused(
                "`instrukt todo reply` requires an active bound `todo-owner` session",
            )
        })?;

        let (issue_number, pr_number) = self.read_orchestrator_targets(project, slug, &caller)?;
        let record_gh = self
            .github
            .record_client(&repository, &|| (self.clock)())
            .map_err(app_err)?;
        let fetched = record_gh
            .fetch_comment_by_key(key, issue_number, pr_number)
            .map_err(|err| map_comment_fetch_err(key, err))?;

        let author_gh = self
            .github
            .author_client(&repository, None, &|| (self.clock)())
            .map_err(app_err)?;
        let posted = match key {
            CommentKey::IssueComment(_) | CommentKey::PrReview(_) => author_gh
                .post(
                    &format!("/issues/{}/comments", fetched.target_number),
                    &json!({ "body": trimmed_body }),
                )
                .map_err(github_err)?,
            CommentKey::PrReviewComment(_) => {
                let top_level = fetched.top_level_comment_id.unwrap_or_else(|| key.id());
                author_gh
                    .post_pr_review_comment_reply(fetched.target_number, top_level, trimmed_body)
                    .map_err(github_err)?
            }
        };

        let comment_id = posted["id"].as_u64().ok_or_else(|| {
            WorkError::refused("GitHub reply response did not include a numeric comment `id`")
        })?;
        let comment_url = posted["html_url"]
            .as_str()
            .filter(|u| !u.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                format!(
                    "https://github.com/{repository}/issues/{}#issuecomment-{comment_id}",
                    fetched.target_number
                )
            });

        Ok(GitHubReplyOutcome {
            comment_url,
            comment_id,
        })
    }

    /// Fail-closed turn-origin guard blocking `--by human` and `--carry-from`
    /// while the caller's session (or, for a child binding on `slug`, `slug`'s
    /// active bound `todo-owner` session) is executing or has an
    /// unobservable live GitHub-mention turn (`approvals`, `L-ARCH-1`).
    ///
    /// Runs outside `state/writer.lock`.
    pub(super) fn check_local_approval_turn_guard(
        &self,
        project: &ProjectRef,
        slug: &TodoSlug,
    ) -> Result<(), WorkError> {
        let config = Configuration::load(&self.home, Some(&project.root))?;
        let Some(caller) = self.acting(&config)? else {
            return Ok(());
        };
        check_not_github_mention_turn(
            &self.home,
            &self.env,
            &self.runtimes,
            &caller,
            "the calling session",
        )?;

        let store = Store::new(&self.home, &project.slug);
        let items = store.items()?;
        let Some(item) = items
            .iter()
            .find(|item| item.record.slug == *slug && item.record.status != TodoStatus::Removed)
        else {
            return Ok(());
        };
        let is_child_binding = item
            .record
            .bindings
            .iter()
            .any(|b| b.session.as_ref() == Some(&caller) && !is_driver_role(b.role.as_str()));
        if !is_child_binding {
            return Ok(());
        }
        let parent_orchestrator = active_orchestrator_session(&item.record)
            .or_else(|| {
                item.record
                    .claim
                    .as_ref()
                    .and_then(|c| c.session.as_ref())
                    .cloned()
            })
            .filter(|s| s != &caller);
        if let Some(orch) = parent_orchestrator {
            check_not_github_mention_turn(
                &self.home,
                &self.env,
                &self.runtimes,
                &orch,
                "this todo's bound todo-owner session",
            )?;
        }
        Ok(())
    }

    /// Records a GitHub-attributed gate decision (`--prd-approved`,
    /// `--task-approved`, or `--request-changes <prd|task>`) under two-part
    /// owner-only admission (`approvals`, `github-record`).
    ///
    /// Performs all runtime provenance reads, `state/instrukt.db` WAL reads,
    /// and live GitHub REST/GraphQL verification outside `state/writer.lock`,
    /// then commits atomically under `state/writer.lock` with ZERO
    /// `approval_attention` rows (`F-2`).
    pub fn stamp_from_github_comment(
        &self,
        project: &ProjectRef,
        slug: &TodoSlug,
        request: &GitHubCommentStampRequest,
    ) -> Result<Outcome<StampRecord>, WorkError> {
        if let Some(home) = self.elsewhere(project, slug)? {
            return home.decide(request);
        }
        let cited_key = CommentKey::parse(&request.comment_key).ok_or_else(|| {
            WorkError::refused(format!(
                "invalid `--github-comment` key `{}`; expected `issue-comment:<id>`, `pr-review:<id>`, or `pr-review-comment:<id>`",
                request.comment_key
            ))
        })?;
        let cited_key_str = cited_key.to_string();
        if let Some(prefix) = &request.digest_prefix
            && prefix.trim().is_empty()
        {
            return Err(WorkError::refused("`--digest` must not be empty"));
        }
        if let Some(prefix) = &request.comment_digest_prefix {
            validate_hex_prefix("--comment-digest", prefix)?;
        }

        let config = Configuration::load(&self.home, Some(&project.root))?;
        let repository = self.github_repository(project, &config)?;
        let configured_approvers: Vec<String> = config
            .github_approvers()?
            .into_iter()
            .map(str::to_owned)
            .collect();
        let caller = self.acting(&config)?.ok_or_else(|| {
            WorkError::refused(
                "`--github-comment` requires an active `todo-owner` session handling a GitHub mention for this todo",
            )
        })?;

        // Lock-free snapshot read of the todo record and reflected issue/PR.
        let (todo_id, issue_number, pr_number) = {
            let store = Store::new(&self.home, &project.slug);
            let items = store.items()?;
            let item = items
                .iter()
                .find(|item| item.record.slug == *slug && item.record.status != TodoStatus::Removed)
                .ok_or_else(|| WorkError::refused(format!("unknown todo `{slug}`")))?;
            if !is_active_orchestrator(&item.record, &caller) {
                return Err(WorkError::refused(format!(
                    "`--github-comment` may only be run by the active bound `{TODO_OWNER_ROLE}` session for `{slug}`"
                )));
            }
            if item
                .record
                .stamps
                .iter()
                .any(|s| s.source_comment_key.as_deref() == Some(cited_key_str.as_str()))
            {
                return Err(WorkError::refused(format!(
                    "comment `{cited_key_str}` has already recorded a decision on `{slug}`"
                )));
            }
            let target = approval_target(&item.record, request.kind.gate())?;
            if matches!(request.kind, GitHubDecisionKind::Approve(ApprovalGate::Prd)) {
                super::_stamps::require_prd_review_for_approval(&item.record, &target)?;
            }
            if let Some(prefix) = &request.digest_prefix {
                verify_digest_prefix(&target, prefix)?;
            }
            let issue_number = item.reflection.issue.map(|i| i.number);
            let pr_number = item.reflection.pull;
            if issue_number.is_none() && pr_number.is_none() {
                return Err(WorkError::refused(format!(
                    "todo `{slug}` has no reflected GitHub issue or pull request"
                )));
            }
            (item.record.id.clone(), issue_number, pr_number)
        };

        // Part 1: verify active turn provenance targets THIS todo and its
        // triggering mention is live-verified owner-only addressed on GitHub.
        let provenance = check_session_provenance(&self.home, &self.env, &self.runtimes, &caller)
            .map_err(|err| {
            WorkError::refused(format!("turn provenance check failed: {err}"))
        })?;
        let active_mention = match provenance {
            TurnProvenance::ActiveGitHubMention(active) => active,
            TurnProvenance::UnobservableGitHubMention { reason } => {
                return Err(WorkError::refused(format!(
                    "refusing `--github-comment`: active GitHub-mention provenance is unobservable ({reason})"
                )));
            }
            TurnProvenance::NotGitHubMention => {
                return Err(WorkError::refused(
                    "`--github-comment` requires an active GitHub-mention turn on this todo",
                ));
            }
        };
        if active_mention.todo_id != todo_id.as_str() {
            return Err(WorkError::refused(format!(
                "active GitHub-mention turn targets another todo (`{}`), not `{slug}` (`{todo_id}`)",
                active_mention.todo_id
            )));
        }
        let trigger_key = CommentKey::parse(&active_mention.comment_key).ok_or_else(|| {
            WorkError::refused(format!(
                "active GitHub-mention turn carries invalid trigger comment key `{}`",
                active_mention.comment_key
            ))
        })?;

        let author_slug = self.github.author_app_slug(None).map_err(app_err)?;
        let record_gh = self
            .github
            .record_client(&repository, &|| (self.clock)())
            .map_err(app_err)?;
        let mut verify_cx = OwnerVerifyContext {
            gh: &record_gh,
            issue_number,
            pr_number,
            author_slug: &author_slug,
            configured_approvers: &configured_approvers,
            role_cache: BTreeMap::new(),
        };

        let verified_trigger = verify_cx.verify(trigger_key, "triggering")?;

        // Part 2: verify cited comment is either the triggering comment or a
        // previously handed-over mention for this todo, live-verify it as
        // owner-only addressed on GitHub, and verify the interpreting agent
        // actually observed the current admitted text before selecting this
        // decision (F-1).
        let verified_cited = if cited_key == trigger_key {
            let current_body = verified_trigger.stripped_body.trim();
            if current_body.is_empty() {
                return Err(WorkError::refused(format!(
                    "comment `{cited_key_str}` has no visible text after stripping HTML comments"
                )));
            }
            verify_observed_comment_text(
                &cited_key_str,
                current_body,
                Some(active_mention.delivered_body.trim()),
                request.comment_digest_prefix.as_deref(),
            )?;
            verified_trigger
        } else {
            let handed_over = is_mention_handed_over(&self.home, todo_id.as_str(), &cited_key_str)
                .map_err(|err| match err {
                    StateError::Db(db) => WorkError::StateDb(db),
                    other => WorkError::refused(format!(
                        "cannot verify prior mention handover for `{cited_key_str}`: {other}"
                    )),
                })?;
            if !handed_over {
                return Err(WorkError::refused(format!(
                    "comment `{cited_key_str}` was never handed over as a mention for `{slug}`"
                )));
            }
            let verified_cited = verify_cx.verify(cited_key, "cited")?;
            let trigger_body = verified_trigger.stripped_body.trim();
            if trigger_body.is_empty() {
                return Err(WorkError::refused(format!(
                    "triggering comment `{trigger_key}` has no visible text after stripping HTML comments"
                )));
            }
            let cited_body = verified_cited.stripped_body.trim();
            if cited_body.is_empty() {
                return Err(WorkError::refused(format!(
                    "comment `{cited_key_str}` has no visible text after stripping HTML comments"
                )));
            }
            let trigger_key_str = trigger_key.to_string();
            let delivered_cited = active_mention
                .delivered_context_bodies
                .get(&cited_key_str)
                .map(|s| s.trim());
            verify_observed_trigger_and_cited(
                &trigger_key_str,
                trigger_body,
                active_mention.delivered_body.trim(),
                &cited_key_str,
                cited_body,
                delivered_cited,
                request.comment_digest_prefix.as_deref(),
            )?;
            verified_cited
        };

        let author_login = verified_cited.fetched.author_login;
        let source_comment_url = verified_cited.fetched.html_url;
        let writer_logins: Vec<String> = verified_cited
            .writers
            .into_iter()
            .map(|w| w.login)
            .collect();
        let decision_words = verified_cited.stripped_body.trim().to_owned();
        if decision_words.is_empty() {
            return Err(WorkError::refused(format!(
                "comment `{cited_key_str}` has no visible text after stripping HTML comments"
            )));
        }

        // Atomic commit under `state/writer.lock` with ZERO `approval_attention` rows.
        let mut s = Session::open(self, project)?;
        let index = s.enter(slug)?;
        let record = s.items[index].record.clone();
        if record.id != todo_id {
            return Err(WorkError::refused(format!(
                "todo `{slug}` identity changed while verifying `{cited_key_str}`"
            )));
        }
        if record
            .stamps
            .iter()
            .any(|stamp| stamp.source_comment_key.as_deref() == Some(cited_key_str.as_str()))
        {
            return Err(WorkError::refused(format!(
                "comment `{cited_key_str}` has already recorded a decision on `{slug}`"
            )));
        }
        let target = approval_target(&record, request.kind.gate())?;
        if matches!(request.kind, GitHubDecisionKind::Approve(ApprovalGate::Prd)) {
            super::_stamps::require_prd_review_for_approval(&record, &target)?;
        }
        if let Some(prefix) = &request.digest_prefix {
            verify_digest_prefix(&target, prefix)?;
        }

        let fact = match request.kind {
            GitHubDecisionKind::Approve(gate) => StampFact::Approval {
                gate,
                by: ApprovedBy::Human,
                target,
                carried_from: None,
                carried_stamp: None,
                reasoning: None,
                decision_words: Some(decision_words),
                source_comment_url: Some(source_comment_url),
                writers: Some(writer_logins),
                source_action: None,
            },
            GitHubDecisionKind::RequestChanges(gate) => StampFact::ChangesRequested {
                gate,
                target: Some(target),
                reason: decision_words.clone(),
                decision_words: Some(decision_words),
                source_comment_url: Some(source_comment_url),
                writers: Some(writer_logins),
            },
        };
        let stamp = StampRecord {
            source_comment_key: Some(cited_key_str),
            fact,
            at: s.now,
            role: None,
            actor: Actor::GitHub {
                login: author_login,
            },
            model: None,
            eval_fingerprint: EvalFingerprint::current(self.home())?.map(|f| f.fingerprint),
            human_involved: None,
            sequence: 0,
            model_provenance: ModelProvenance::OutsideSession,
        };

        let autostart = s.config.runner_autostart()?;
        let irreversible_sign_off = s.config.workflow_irreversible_sign_off()?;
        let is_irreversibility_approval = matches!(
            request.kind,
            GitHubDecisionKind::Approve(ApprovalGate::Irreversibility)
        );
        let gate_meta = super::_ops::WorkGateMeta {
            actor: stamp.actor.clone(),
            now: s.now,
            role: None,
            eval_fingerprint: stamp.eval_fingerprint.clone(),
            model: None,
            model_provenance: ModelProvenance::OutsideSession,
        };
        let mut recorded_stamp = None;
        s.commit("stamped", |s| {
            let record = &mut s.items[index].record;
            let was_in_active_build = crate::evidence::in_active_build(
                &record.stamps,
                &super::_ops::artifact_histories(record),
            );
            let mut stamp = stamp;
            stamp.sequence = record.next_sequence();
            recorded_stamp = Some(stamp.clone());
            record.stamps.push(stamp);
            if is_irreversibility_approval {
                super::_ops::place_work_gate_hold_after_sign_off(
                    record,
                    &autostart,
                    irreversible_sign_off,
                    was_in_active_build,
                    &gate_meta,
                );
            }
            Ok(())
        })?;
        let recorded = recorded_stamp
            .ok_or_else(|| WorkError::refused("recorded stamp missing after commit"))?;
        Ok(Outcome {
            value: recorded,
            reflection: s.status(index),
            docs_changed: std::mem::take(&mut s.docs_changed),
        })
    }

    /// The project's GitHub repository: its setting, or else the remote its
    /// default branch tracks.
    fn github_repository(
        &self,
        project: &ProjectRef,
        config: &Configuration,
    ) -> Result<String, WorkError> {
        let api_url = github::api_url(&self.home)?;
        Ok(github::repository(config, &api_url, &project.root)?)
    }

    /// Live-fetches a retained GitHub mention's current comment text and
    /// complete writer set (author + every editor) outside all database locks
    /// so delayed delivery, replay, and rejection-retry act on current admitted
    /// text (`github-record`, Edits and deletions).
    pub fn refresh_mention(
        &self,
        project: &ProjectRef,
        todo_id: &str,
        comment_key_raw: &str,
        now: Timestamp,
    ) -> Result<RefreshedMention, WorkError> {
        let Some(key) = CommentKey::parse(comment_key_raw) else {
            return Ok(RefreshedMention::Withdrawn {
                reason: format!("invalid GitHub mention comment key `{comment_key_raw}`"),
            });
        };
        let config = Configuration::load(&self.home, Some(&project.root))?;
        let repository = match self.github_repository(project, &config) {
            Ok(repository) => repository,
            Err(WorkError::Repository(error @ ResolveError::NoRepository { .. })) => {
                return Ok(RefreshedMention::Withdrawn {
                    reason: error.to_string(),
                });
            }
            Err(error) => return Err(error),
        };
        let store = Store::new(&self.home, &project.slug);
        let items = store.items()?;
        let Some(item) = items.iter().find(|item| {
            item.record.id.as_str() == todo_id && item.record.status != TodoStatus::Removed
        }) else {
            return Ok(RefreshedMention::Withdrawn {
                reason: format!("todo `{todo_id}` no longer exists"),
            });
        };
        let issue_number = item.reflection.issue.map(|i| i.number);
        let pr_number = item.reflection.pull;
        if issue_number.is_none() && pr_number.is_none() {
            return Ok(RefreshedMention::Withdrawn {
                reason: format!(
                    "todo `{}` has no reflected GitHub issue or pull request",
                    item.record.slug
                ),
            });
        }
        let author_slug = match self.github.author_app_slug(None) {
            Ok(slug) => slug,
            Err(err) => {
                return Ok(RefreshedMention::Deferred {
                    reason: format!("author App identity unavailable: {err}"),
                });
            }
        };
        let record_gh = match self.github.record_client(&repository, &|| now) {
            Ok(client) => client,
            Err(err) => {
                return Ok(RefreshedMention::Deferred {
                    reason: format!("project App credential unavailable: {err}"),
                });
            }
        };
        let fetched = match record_gh.fetch_comment_by_key(key, issue_number, pr_number) {
            Ok(fetched) => fetched,
            Err(GitHubError::NotFound { .. }) => {
                return Ok(RefreshedMention::Withdrawn {
                    reason: format!(
                        "comment `{key}` was deleted or no longer belongs to this todo"
                    ),
                });
            }
            Err(GitHubError::Invalid { detail, .. }) => {
                return Ok(RefreshedMention::Withdrawn { reason: detail });
            }
            Err(err) => {
                return Ok(RefreshedMention::Deferred {
                    reason: format!("GitHub live refresh failed for `{key}`: {err}"),
                });
            }
        };
        if fetched.author_is_bot {
            return Ok(RefreshedMention::Withdrawn {
                reason: format!(
                    "comment `{key}` was authored by bot account `@{}`",
                    fetched.author_login
                ),
            });
        }
        let stripped_body = strip_html_comments(&fetched.body);
        if !mentions_handle(&stripped_body, &author_slug) {
            return Ok(RefreshedMention::Withdrawn {
                reason: format!(
                    "comment `{key}` no longer addresses `@{author_slug}` in visible text"
                ),
            });
        }
        let writers = match record_gh.fetch_comment_writers(&fetched.node_id) {
            Ok(writers) if !writers.is_empty() => writers,
            Ok(_) => {
                return Ok(RefreshedMention::Withdrawn {
                    reason: format!("comment `{key}` reported no writers; refusing fail-closed"),
                });
            }
            Err(GitHubError::IncompleteOrDeletedEditor { detail, .. }) => {
                return Ok(RefreshedMention::Withdrawn {
                    reason: format!(
                        "comment `{key}` has incomplete or deleted edit history: {detail}"
                    ),
                });
            }
            Err(err) => {
                return Ok(RefreshedMention::Deferred {
                    reason: format!("GitHub writer refresh failed for `{key}`: {err}"),
                });
            }
        };
        let mut roles: BTreeMap<String, CollaboratorRole> = BTreeMap::new();
        for writer in &writers {
            let lower = writer.login.to_ascii_lowercase();
            if roles.contains_key(&lower) {
                continue;
            }
            match record_gh.collaborator_role(&writer.login) {
                Ok(role) => {
                    roles.insert(lower, role);
                }
                Err(err) => {
                    return Ok(RefreshedMention::Deferred {
                        reason: format!(
                            "GitHub collaborator lookup failed for `@{}`: {err}",
                            writer.login
                        ),
                    });
                }
            }
        }
        let configured_approvers: Vec<String> = config
            .github_approvers()?
            .into_iter()
            .map(str::to_owned)
            .collect();
        match classify_writers(&writers, &roles, &configured_approvers) {
            WriterClass::TrustedCollaborator { owners_only } => Ok(RefreshedMention::Admitted {
                comment_url: fetched.html_url,
                writers: writers.into_iter().map(|w| w.login).collect(),
                owners_only,
                stripped_body,
            }),
            WriterClass::Bot | WriterClass::NonCollaborator => Ok(RefreshedMention::Withdrawn {
                reason: format!("comment `{key}` now includes a disallowed writer"),
            }),
        }
    }

    fn read_orchestrator_targets(
        &self,
        project: &ProjectRef,
        slug: &TodoSlug,
        caller: &SessionRef,
    ) -> Result<(Option<u64>, Option<u64>), WorkError> {
        let store = Store::new(&self.home, &project.slug);
        let items = store.items()?;
        let item = items
            .iter()
            .find(|item| item.record.slug == *slug && item.record.status != TodoStatus::Removed)
            .ok_or_else(|| WorkError::refused(format!("unknown todo `{slug}`")))?;
        if !is_active_orchestrator(&item.record, caller) {
            return Err(WorkError::refused(format!(
                "`instrukt todo reply` may only be run by the active bound `{TODO_OWNER_ROLE}` session for `{slug}`"
            )));
        }
        let issue = item.reflection.issue.map(|i| i.number);
        let pull = item.reflection.pull;
        if issue.is_none() && pull.is_none() {
            return Err(WorkError::refused(format!(
                "todo `{slug}` has no reflected GitHub issue or pull request"
            )));
        }
        Ok((issue, pull))
    }
}

fn is_driver_role(role: &str) -> bool {
    role == TODO_OWNER_ROLE
}

fn is_active_orchestrator(record: &TodoRecord, caller: &SessionRef) -> bool {
    record.bindings.iter().any(|b| {
        is_driver_role(b.role.as_str())
            && b.attempt.released_at.is_none()
            && b.session.as_ref() == Some(caller)
    })
}

fn active_orchestrator_session(record: &TodoRecord) -> Option<SessionRef> {
    record
        .bindings
        .iter()
        .rev()
        .find(|b| {
            is_driver_role(b.role.as_str())
                && b.attempt.released_at.is_none()
                && b.session.is_some()
        })
        .and_then(|b| b.session.clone())
}

fn check_not_github_mention_turn(
    home: &instrukt_core::home::Home,
    env: &instrukt_core::config::Env,
    runtimes: &instrukt_runtime::RuntimeRegistry,
    session: &SessionRef,
    subject: &str,
) -> Result<(), WorkError> {
    let provenance = check_session_provenance(home, env, runtimes, session)
        .map_err(|err| WorkError::refused(format!("turn provenance check failed: {err}")))?;
    match provenance {
        TurnProvenance::NotGitHubMention => Ok(()),
        TurnProvenance::ActiveGitHubMention(_) => Err(WorkError::refused(format!(
            "cannot record `--by human` or `--carry-from` while {subject} (`{session}`) is executing a GitHub-mention turn; record a GitHub owner's decision with `--github-comment <comment-key>`, or record a local human decision outside GitHub-mention turns"
        ))),
        TurnProvenance::UnobservableGitHubMention { reason } => Err(WorkError::refused(format!(
            "refusing `--by human` or `--carry-from` while {subject} (`{session}`) has an unobservable live GitHub-mention turn ({reason}); record a GitHub owner's decision with `--github-comment <comment-key>` once observable, or wait for a local human turn"
        ))),
    }
}

struct OwnerVerifyContext<'a> {
    gh: &'a GitHub,
    issue_number: Option<u64>,
    pr_number: Option<u64>,
    author_slug: &'a str,
    configured_approvers: &'a [String],
    role_cache: BTreeMap<String, CollaboratorRole>,
}

impl OwnerVerifyContext<'_> {
    fn verify(&mut self, key: CommentKey, label: &str) -> Result<VerifiedOwnerComment, WorkError> {
        let fetched = self
            .gh
            .fetch_comment_by_key(key, self.issue_number, self.pr_number)
            .map_err(|err| map_comment_fetch_err(key, err))?;
        if fetched.author_is_bot {
            return Err(WorkError::refused(format!(
                "{label} comment `{key}` was authored by bot account `@{}` and cannot authorize a gate decision",
                fetched.author_login
            )));
        }
        let stripped_body = strip_html_comments(&fetched.body);
        if !mentions_handle(&stripped_body, self.author_slug) {
            return Err(WorkError::refused(format!(
                "{label} comment `{key}` does not address `@{}` in visible text",
                self.author_slug
            )));
        }
        let writers = self
            .gh
            .fetch_comment_writers(&fetched.node_id)
            .map_err(|err| match err {
                GitHubError::IncompleteOrDeletedEditor { detail, .. } => WorkError::refused(format!(
                    "{label} comment `{key}` has incomplete or deleted edit history ({detail}); refusing fail-closed"
                )),
                other => github_err(other),
            })?;
        if writers.is_empty() {
            return Err(WorkError::refused(format!(
                "{label} comment `{key}` reported no writers; refusing fail-closed"
            )));
        }
        for writer in &writers {
            if writer.is_bot {
                return Err(WorkError::refused(format!(
                    "{label} comment `{key}` was written or edited by bot account `@{}`",
                    writer.login
                )));
            }
            let lower = writer.login.to_ascii_lowercase();
            let role = if let Some(cached) = self.role_cache.get(&lower) {
                cached
            } else {
                let fetched_role = self
                    .gh
                    .collaborator_role(&writer.login)
                    .map_err(github_err)?;
                self.role_cache.entry(lower).or_insert(fetched_role)
            };
            if role.is_bot {
                return Err(WorkError::refused(format!(
                    "{label} comment `{key}` writer `@{}` is a bot account",
                    writer.login
                )));
            }
            let is_owner = super::_github_surfaces::is_project_owner(
                role,
                &writer.login,
                self.configured_approvers,
            );
            if !is_owner {
                return Err(WorkError::refused(format!(
                    "{label} comment `{key}` writer `@{}` is not a project owner (must be a repository admin or a listed `github.approvers` collaborator with write access)",
                    writer.login
                )));
            }
        }
        Ok(VerifiedOwnerComment {
            fetched,
            stripped_body,
            writers,
        })
    }
}

fn comment_text_digest(stripped_body: &str) -> ContentDigest {
    ContentDigest::of(stripped_body.trim())
}

fn combined_comment_text_digest(
    trigger_key: &str,
    trigger_body: &str,
    cited_key: &str,
    cited_body: &str,
) -> ContentDigest {
    let trigger_digest = comment_text_digest(trigger_body);
    let cited_digest = comment_text_digest(cited_body);
    ContentDigest::of(&format!(
        "trigger:{trigger_key}:{trigger_digest}\ncited:{cited_key}:{cited_digest}"
    ))
}

fn digest_short_prefix(digest: &ContentDigest) -> &str {
    let hex = digest
        .as_str()
        .strip_prefix("sha256:")
        .unwrap_or(digest.as_str());
    &hex[..hex.len().min(12)]
}

fn validate_hex_prefix<'a>(flag: &str, given: &'a str) -> Result<&'a str, WorkError> {
    let trimmed = given.trim();
    let given_hex = trimmed.strip_prefix("sha256:").unwrap_or(trimmed);
    if given_hex.is_empty() || !given_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(WorkError::refused(format!(
            "invalid `{flag}` value `{given}`; expected a SHA-256 hex digest or prefix"
        )));
    }
    Ok(given_hex)
}

fn digest_matches_prefix(target: &ContentDigest, given_hex: &str) -> bool {
    let target_hex = target
        .as_str()
        .strip_prefix("sha256:")
        .unwrap_or(target.as_str());
    target_hex
        .to_ascii_lowercase()
        .starts_with(&given_hex.to_ascii_lowercase())
}

fn verify_observed_comment_text(
    comment_key: &str,
    current_body: &str,
    delivered_body: Option<&str>,
    comment_digest_prefix: Option<&str>,
) -> Result<(), WorkError> {
    let current_digest = comment_text_digest(current_body);
    let current_prefix = digest_short_prefix(&current_digest);
    if let Some(given) = comment_digest_prefix {
        let given_hex = validate_hex_prefix("--comment-digest", given)?;
        if !digest_matches_prefix(&current_digest, given_hex) {
            return Err(WorkError::refused(format!(
                "stale `--comment-digest` `{given}` for `{comment_key}`; current admitted text (`--comment-digest {current_prefix}`):\n{current_body}"
            )));
        }
        return Ok(());
    }
    match delivered_body {
        Some(delivered) if delivered == current_body => Ok(()),
        Some(_) => Err(WorkError::refused(format!(
            "comment `{comment_key}` was edited after delivery; re-read its current admitted text and re-run with `--comment-digest {current_prefix}` only if it still states this decision:\n{current_body}"
        ))),
        None => Err(WorkError::refused(format!(
            "comment `{comment_key}` was not delivered in this turn's context; read its current admitted text and re-run with `--comment-digest {current_prefix}` only if it states this decision:\n{current_body}"
        ))),
    }
}

fn verify_observed_trigger_and_cited(
    trigger_key: &str,
    trigger_body: &str,
    delivered_trigger: &str,
    cited_key: &str,
    cited_body: &str,
    delivered_cited: Option<&str>,
    comment_digest_prefix: Option<&str>,
) -> Result<(), WorkError> {
    let current_digest =
        combined_comment_text_digest(trigger_key, trigger_body, cited_key, cited_body);
    let current_prefix = digest_short_prefix(&current_digest);
    if let Some(given) = comment_digest_prefix {
        let given_hex = validate_hex_prefix("--comment-digest", given)?;
        if !digest_matches_prefix(&current_digest, given_hex) {
            return Err(WorkError::refused(format!(
                "stale `--comment-digest` `{given}` for triggering `{trigger_key}` and cited `{cited_key}`; current admitted texts (`--comment-digest {current_prefix}`):\ntriggering `{trigger_key}`:\n{trigger_body}\ncited `{cited_key}`:\n{cited_body}"
            )));
        }
        return Ok(());
    }
    let trigger_changed = trigger_body != delivered_trigger;
    let cited_missing = delivered_cited.is_none();
    let cited_changed = delivered_cited.is_some_and(|delivered| delivered != cited_body);
    if !trigger_changed && !cited_missing && !cited_changed {
        return Ok(());
    }
    let reason = match (trigger_changed, cited_missing, cited_changed) {
        (true, true, _) => format!(
            "triggering comment `{trigger_key}` was edited after delivery and cited comment `{cited_key}` was not delivered in this turn's context"
        ),
        (true, false, true) => format!(
            "triggering comment `{trigger_key}` and cited comment `{cited_key}` were edited after delivery"
        ),
        (true, false, false) => {
            format!("triggering comment `{trigger_key}` was edited after delivery")
        }
        (false, true, _) => {
            format!("cited comment `{cited_key}` was not delivered in this turn's context")
        }
        (false, false, true) => format!("cited comment `{cited_key}` was edited after delivery"),
        (false, false, false) => unreachable!(),
    };
    Err(WorkError::refused(format!(
        "{reason}; re-read both current admitted texts and re-run with `--comment-digest {current_prefix}` only if they still state this decision:\ntriggering `{trigger_key}`:\n{trigger_body}\ncited `{cited_key}`:\n{cited_body}"
    )))
}

fn verify_digest_prefix(target: &ContentDigest, given: &str) -> Result<(), WorkError> {
    let given_hex = validate_hex_prefix("--digest", given)?;
    if !digest_matches_prefix(target, given_hex) {
        return Err(WorkError::refused(format!(
            "stale `--digest` `{given}`: current gate evidence digest is `{target}`"
        )));
    }
    Ok(())
}

fn map_comment_fetch_err(key: CommentKey, err: GitHubError) -> WorkError {
    match err {
        GitHubError::NotFound { .. } => WorkError::refused(format!(
            "comment `{key}` was not found on GitHub or does not belong to this todo's reflected issue or pull request"
        )),
        GitHubError::Invalid { detail, .. } => WorkError::refused(detail),
        other => github_err(other),
    }
}

fn github_err(err: GitHubError) -> WorkError {
    WorkError::refused(format!("GitHub verification failed: {err}"))
}

fn app_err(err: instrukt_core::github::AppError) -> WorkError {
    WorkError::refused(format!("GitHub App error: {err}"))
}

#[cfg(test)]
mod tests {
    use super::{
        combined_comment_text_digest, comment_text_digest, digest_short_prefix,
        verify_observed_trigger_and_cited,
    };

    const TRIGGER: (&str, &str) = ("issue-comment:2", "Please record the approval above.");
    const CITED: (&str, &str) = ("issue-comment:1", "Approved.");

    /// Checks a decision that cites [`CITED`] in a turn whose [`TRIGGER`] was
    /// delivered as `delivered`.
    fn check(delivered: &str, digest: Option<&str>) -> Result<(), String> {
        verify_observed_trigger_and_cited(
            TRIGGER.0,
            TRIGGER.1,
            delivered,
            CITED.0,
            CITED.1,
            Some(CITED.1),
            digest,
        )
        .map_err(|refusal| refusal.to_string())
    }

    #[test]
    fn a_cited_comment_decides_when_the_agent_read_both_texts_as_they_stand() {
        assert_eq!(check(TRIGGER.1, None), Ok(()));
    }

    #[test]
    fn a_trigger_edited_after_delivery_needs_the_digest_of_both_texts() {
        insta::assert_snapshot!("edited-trigger", check("Wait.", None).unwrap_err());
        let cited = comment_text_digest(CITED.1);
        insta::assert_snapshot!(
            "digest-of-the-cited-text-alone",
            check("Wait.", Some(digest_short_prefix(&cited))).unwrap_err()
        );
        let both = combined_comment_text_digest(TRIGGER.0, TRIGGER.1, CITED.0, CITED.1);
        assert_eq!(check("Wait.", Some(digest_short_prefix(&both))), Ok(()));
    }
}
