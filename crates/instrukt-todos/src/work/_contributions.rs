//! Work-owned outside-contribution decision settlement and Git custody
//! (`project/instrukt/spec/feature/work/contribution-adoption`).
//!
//! Reads source PR discussion comments chronologically under the project App's
//! `Operation::ContributionRead` credential using `contribution_action_cursors`
//! and `CONTRIBUTIONS_PREFIX` conditional validators. Only exact standalone
//! `adopt <head> <offer>` or `decline <head> <offer>` comments posted after
//! the verified current offer count, with live re-fetch by [`CommentKey`],
//! full GraphQL `userContentEdits` writer verification, live `is_project_owner`
//! check for every writer, live PR head/comparison revalidation, isolated Git
//! custody pin outside all locks, and atomic compare-and-set settlement inside
//! `Session::commit_with`.

use std::cmp::Ordering;
use std::path::Path;

use instrukt_core::config::ContributionBar;
use instrukt_core::git::{self, ComparisonError, ComparisonLimits};
use instrukt_core::home::Home;
use instrukt_core::ids::CommitSha;
use instrukt_core::machine;
use instrukt_core::state_db::StateDb;
use instrukt_runner::contributions::{ComparisonDigestInput, comparison_digest};
use instrukt_runner::interfaces::{ProjectRef, ReflectionScope, TodoKind};
use instrukt_runner::runtime::WorktreeResolution;
use instrukt_runner::state::{
    ContributionObservationRecord, RunnerState, current_contribution_offer_in_tx,
    load_project_contribution_observations,
};
use instrukt_runner::validators::CONTRIBUTIONS_PREFIX;
use jiff::Timestamp;
use serde_json::Value;

use super::_error::WorkError;
use super::_github::GitHubError;
use super::_github_surfaces::{
    CommentKey, ConditionalList, compare_entry_timestamps, is_project_owner,
};
use super::_model::{TodoId, TodoRecord, digest_of};
use super::_ops::{NewRecordInit, build_new_record, pick_free_contribution_slug};
use super::_reflection_session::ReflectionSession;
use super::_store::LocalItem;
use super::_store_contributions::{
    ActionCursor, DeclineSettlementInput, FinalizeAdoptionInput, finalize_adoption_in_tx,
    insert_decline_settlement_in_tx, load_action_cursor, load_action_validator,
    load_settlement_for_source, load_settlement_for_todo, mark_pin_released,
    save_action_cursor_and_validator,
};
use crate::evidence::{Actor, AdoptedContribution, ContentDigest, TodoStatus};

/// Parsed standalone owner decision command on an outside pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecisionCommand {
    Adopt { head: CommitSha, offer_id: String },
    Decline { head: CommitSha, offer_id: String },
}

impl DecisionCommand {
    pub fn head(&self) -> &CommitSha {
        match self {
            Self::Adopt { head, .. } | Self::Decline { head, .. } => head,
        }
    }

    pub fn offer_id(&self) -> &str {
        match self {
            Self::Adopt { offer_id, .. } | Self::Decline { offer_id, .. } => offer_id,
        }
    }
}

/// Parses strictly one standalone single-line decision command:
/// `adopt <head_sha> <offer_id>` or `decline <head_sha> <offer_id>`.
///
/// Rejects prose, mentions (`@bot ...`), multi-line replies, quotes, extra
/// tokens, invalid commit SHAs, or non-identifier offer tokens.
pub fn parse_decision_command(body: &str) -> Option<DecisionCommand> {
    let trimmed = body.trim();
    if trimmed.is_empty() || trimmed.contains('\n') || trimmed.contains('\r') {
        return None;
    }
    let mut parts = trimmed.split_ascii_whitespace();
    let verb = parts.next()?;
    let head_raw = parts.next()?;
    let offer_raw = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let head = CommitSha::parse(head_raw).ok()?;
    if offer_raw.is_empty()
        || !offer_raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    let offer_id = offer_raw.to_owned();
    match verb {
        "adopt" => Some(DecisionCommand::Adopt { head, offer_id }),
        "decline" => Some(DecisionCommand::Decline { head, offer_id }),
        _ => None,
    }
}

/// Builds the private local Git custody pin ref name for one adopted todo.
pub(crate) fn adoption_pin_ref(todo_id: &str) -> String {
    format!("refs/instrukt/adopted/{todo_id}")
}

/// Formats the immutable attributed `input` artifact recorded locally when an
/// owner adopts an outside contribution, keeping the owner's authorization
/// separate from the contributor's proposal text.
pub(crate) fn format_adopted_input(input: &AdoptedInputParts<'_>) -> String {
    let decision_link = input
        .decision_comment_url
        .unwrap_or(input.decision_comment_key);
    format!(
        "## Owner adoption decision\n\n\
         - **Adopted by:** @{owner}\n\
         - **Decision comment:** {decision_link}\n\
         - **Offer ID:** `{offer_id}`\n\
         - **Decided at:** {decided_at}\n\
         - **Source pull request:** {source_url}\n\
         - **Contributor:** @{contributor}\n\
         - **Adopted head:** `{head}`\n\
         - **Comparison base:** `{base}`\n\
         - **Target branch:** `{target_branch}`\n\n\
         ## Outside contribution intent\n\n\
         ### {title}\n\n\
         {body}\n",
        owner = input.owner_actor,
        offer_id = input.offer_id,
        decided_at = input.decided_at,
        source_url = input.source_url,
        contributor = input.contributor_login,
        head = input.head,
        base = input.comparison_base,
        target_branch = input.target_branch,
        title = input.title,
        body = input.body,
    )
}

pub(crate) struct AdoptedInputParts<'a> {
    pub owner_actor: &'a str,
    pub decision_comment_key: &'a str,
    pub decision_comment_url: Option<&'a str>,
    pub offer_id: &'a str,
    pub decided_at: Timestamp,
    pub source_url: &'a str,
    pub contributor_login: &'a str,
    pub head: &'a CommitSha,
    pub comparison_base: &'a CommitSha,
    pub target_branch: &'a str,
    pub title: &'a str,
    pub body: &'a str,
}

fn action_validator_key(repository: &str, pull_request: u64) -> String {
    format!("{CONTRIBUTIONS_PREFIX}actions:{repository}:{pull_request}")
}

fn comparison_remote_url(project_root: &Path, repository: &str) -> Result<String, String> {
    let raw = git::run(project_root, ["remote", "get-url", "origin"])
        .map_err(|err| format!("cannot read origin remote URL: {err}"))?;
    let trimmed = raw.trim();
    if trimmed.starts_with("file://")
        || trimmed.starts_with('/')
        || Path::new(trimmed).is_dir()
        || trimmed.starts_with("https://")
        || trimmed.starts_with("http://")
    {
        Ok(trimmed.to_owned())
    } else {
        Ok(format!("https://github.com/{repository}.git"))
    }
}

/// Evaluates discussion comments on currently offered, unsettled outside pull
/// requests for this project on its designated serving computer. Runs outside
/// `reflection.lock` and `state/writer.lock` during GitHub and Git I/O, taking
/// the SQLite writer lock only for short atomic compare-and-set settlement and
/// cursor updates.
///
/// Returns `Ok(true)` when any source PR could not be completely inspected or
/// had an unresolved candidate blocking progress (so the caller retains the
/// scope for retry on the next round).
pub(super) fn settle_inbound_contributions(
    reflection: &mut ReflectionSession<'_>,
    scope: &ReflectionScope,
) -> Result<bool, WorkError> {
    let Some(bar) = reflection.session.config.contribution_bar()? else {
        return Ok(false);
    };
    let project_slug = reflection.session.project.slug.clone();
    let Some(serving_computer) = reflection
        .session
        .config
        .contribution_serving_computer(&project_slug)?
    else {
        return Ok(false);
    };
    let local_machine = reflection.session.machine()?;
    if local_machine != serving_computer {
        return Ok(false);
    }

    let runner_state = RunnerState::new(reflection.session.home());
    let observations = match load_project_contribution_observations(&runner_state, &project_slug) {
        Ok(rows) => rows,
        Err(err) => {
            tracing::warn!(
                event = "contribution_observations_unreadable",
                project = %project_slug,
                error = %err
            );
            return Ok(true);
        }
    };

    let repository = reflection.repository.clone();
    let offered: Vec<ContributionObservationRecord> = observations
        .into_iter()
        .filter(|obs| {
            obs.repository.eq_ignore_ascii_case(&repository)
                && obs.bar_passed
                && obs.offer_id.is_some()
                && obs.offer_comment_id.is_some()
                && match scope {
                    ReflectionScope::Sweep => true,
                    ReflectionScope::Notices(numbers) => numbers.contains(&obs.pull_request),
                }
        })
        .collect();
    if offered.is_empty() {
        return Ok(false);
    }

    let approvers: Vec<String> = reflection
        .session
        .config
        .github_approvers()?
        .into_iter()
        .map(str::to_owned)
        .collect();
    let clock = reflection.clock;
    let gh = match reflection
        .session
        .work
        .github
        .contribution_read_client(&repository, &move || clock.now())
    {
        Ok(gh) => gh,
        Err(err) => {
            tracing::warn!(
                event = "contribution_action_reader_unavailable",
                project = %project_slug,
                error = %err
            );
            return Ok(true);
        }
    };

    let mut any_incomplete = false;
    for obs in offered {
        if load_settlement_for_source(
            reflection.session.home(),
            &project_slug,
            &repository,
            obs.pull_request,
        )?
        .is_some()
        {
            continue;
        }
        let incomplete = process_source_pr(reflection, &gh, &bar, &approvers, &obs)?;
        any_incomplete |= incomplete;
    }
    Ok(any_incomplete)
}

fn process_source_pr(
    reflection: &mut ReflectionSession<'_>,
    gh: &super::_github::GitHub,
    bar: &ContributionBar,
    approvers: &[String],
    obs: &ContributionObservationRecord,
) -> Result<bool, WorkError> {
    let project_slug = reflection.session.project.slug.clone();
    let repository = reflection.repository.clone();
    let pr_number = obs.pull_request;
    let Some(expected_offer_id) = obs.offer_id.as_deref() else {
        return Ok(false);
    };
    let Some(offer_comment_id) = obs.offer_comment_id else {
        return Ok(false);
    };

    let validator_key = action_validator_key(&repository, pr_number);
    let existing_cursor = load_action_cursor(
        reflection.session.home(),
        &project_slug,
        &repository,
        pr_number,
    )?;
    let etag = load_action_validator(reflection.session.home(), &project_slug, &validator_key)?;
    let since = existing_cursor.as_ref().map(|c| c.last_comment_at.as_str());

    let listed = match gh.list_issue_comments_conditional(pr_number, etag.as_deref(), since) {
        Ok(ConditionalList::NotModified) => return Ok(false),
        Ok(ConditionalList::Fresh {
            items,
            etag: new_etag,
            incomplete,
            ..
        }) => (items, new_etag, incomplete),
        Err(err) => {
            tracing::warn!(
                event = "contribution_action_list_failed",
                project = %project_slug,
                pull = pr_number,
                error = %err
            );
            return Ok(true);
        }
    };
    let (mut items, new_etag, list_incomplete) = listed;

    items.sort_by(|a, b| {
        let a_at = a["created_at"].as_str().unwrap_or_default();
        let b_at = b["created_at"].as_str().unwrap_or_default();
        compare_entry_timestamps(a_at, b_at).then_with(|| {
            a["id"]
                .as_u64()
                .unwrap_or(0)
                .cmp(&b["id"].as_u64().unwrap_or(0))
        })
    });

    let mut cursor = existing_cursor;
    let mut blocked = list_incomplete;

    for raw in &items {
        let Some(comment_id) = raw["id"].as_u64() else {
            blocked = true;
            break;
        };
        let comment_key = CommentKey::IssueComment(comment_id).to_string();
        let created_at = raw["created_at"].as_str().unwrap_or_default();
        let updated_at = raw["updated_at"].as_str().unwrap_or(created_at);

        // Ignore comments at or before the current project-App offer comment.
        if comment_id <= offer_comment_id {
            continue;
        }
        // Skip already-resolved comments whose timestamp has not moved past the cursor.
        if let Some(cur) = &cursor
            && cursor_covers(cur, updated_at, &comment_key)
        {
            continue;
        }

        let is_bot = raw["user"]["type"]
            .as_str()
            .is_some_and(|t| t.eq_ignore_ascii_case("Bot"))
            || raw["user"]["login"]
                .as_str()
                .is_some_and(|login| login.to_ascii_lowercase().ends_with("[bot]"));
        if is_bot {
            advance_cursor(&mut cursor, &comment_key, updated_at);
            continue;
        }

        let body = raw["body"].as_str().unwrap_or_default();
        let Some(cmd) = parse_decision_command(body) else {
            advance_cursor(&mut cursor, &comment_key, updated_at);
            continue;
        };

        // Stale or cross-offer commands are explicit no-ops that advance past
        // without touching the PR or creating a todo.
        if cmd.head() != &obs.head_sha || cmd.offer_id() != expected_offer_id {
            tracing::info!(
                event = "contribution_decision_stale_ignored",
                project = %project_slug,
                pull = pr_number,
                comment_key = %comment_key
            );
            advance_cursor(&mut cursor, &comment_key, updated_at);
            continue;
        }

        // Candidate matches the current offer: live-fetch by CommentKey, verify
        // every writer via full GraphQL userContentEdits + live collaborator_role,
        // and re-verify live PR head and comparison currency before settling.
        let live_comment = match gh.fetch_comment_by_key(
            CommentKey::IssueComment(comment_id),
            None,
            Some(pr_number),
        ) {
            Ok(comment) => comment,
            Err(GitHubError::NotFound { .. } | GitHubError::Invalid { .. }) => {
                advance_cursor(&mut cursor, &comment_key, updated_at);
                continue;
            }
            Err(err) => {
                tracing::warn!(
                    event = "contribution_decision_comment_unverified",
                    project = %project_slug,
                    pull = pr_number,
                    comment_key = %comment_key,
                    error = %err
                );
                blocked = true;
                break;
            }
        };

        let Some(live_cmd) = parse_decision_command(&live_comment.body) else {
            advance_cursor(&mut cursor, &comment_key, updated_at);
            continue;
        };
        if live_cmd != cmd {
            advance_cursor(&mut cursor, &comment_key, updated_at);
            continue;
        }

        let writers = match gh.fetch_comment_writers(&live_comment.node_id) {
            Ok(writers) if !writers.is_empty() => writers,
            Ok(_) => {
                blocked = true;
                break;
            }
            Err(GitHubError::IncompleteOrDeletedEditor { detail, .. }) => {
                tracing::warn!(
                    event = "contribution_decision_writers_incomplete",
                    project = %project_slug,
                    pull = pr_number,
                    comment_key = %comment_key,
                    detail = %detail
                );
                blocked = true;
                break;
            }
            Err(err) => {
                tracing::warn!(
                    event = "contribution_decision_writers_failed",
                    project = %project_slug,
                    pull = pr_number,
                    comment_key = %comment_key,
                    error = %err
                );
                blocked = true;
                break;
            }
        };

        let mut all_owners = true;
        let mut role_error = false;
        let mut writer_logins = Vec::with_capacity(writers.len());
        for writer in &writers {
            if writer.is_bot {
                all_owners = false;
                break;
            }
            match gh.collaborator_role(&writer.login) {
                Ok(role) => {
                    if role.is_bot || !is_project_owner(&role, &role.login, approvers) {
                        all_owners = false;
                        break;
                    }
                    writer_logins.push(role.login);
                }
                Err(err) => {
                    tracing::warn!(
                        event = "contribution_decision_owner_check_failed",
                        project = %project_slug,
                        pull = pr_number,
                        writer = %writer.login,
                        error = %err
                    );
                    role_error = true;
                    break;
                }
            }
        }
        if role_error {
            blocked = true;
            break;
        }
        if !all_owners {
            tracing::info!(
                event = "contribution_decision_unauthorized_ignored",
                project = %project_slug,
                pull = pr_number,
                comment_key = %comment_key
            );
            advance_cursor(&mut cursor, &comment_key, updated_at);
            continue;
        }

        // Re-verify live PR head, open/non-draft state, and ready comparison
        // immediately before preparing Git custody or settling.
        let live_pr = match gh.read(&format!("/pulls/{pr_number}")) {
            Ok(value) => value,
            Err(err) => {
                tracing::warn!(
                    event = "contribution_decision_pull_recheck_failed",
                    project = %project_slug,
                    pull = pr_number,
                    error = %err
                );
                blocked = true;
                break;
            }
        };
        let Some((live_title, live_body)) =
            verify_live_pull_matches_observation(&live_pr, obs, bar)
        else {
            tracing::info!(
                event = "contribution_decision_pull_moved_before_settle",
                project = %project_slug,
                pull = pr_number,
                comment_key = %comment_key
            );
            blocked = true;
            break;
        };

        let owner_actor = writer_logins
            .first()
            .cloned()
            .unwrap_or_else(|| live_comment.author_login.clone());
        let decided_at = live_comment
            .created_at
            .parse::<Timestamp>()
            .unwrap_or(reflection.session.now);
        let decision_url = (!live_comment.html_url.is_empty()).then_some(live_comment.html_url);

        let settled = match live_cmd {
            DecisionCommand::Adopt { .. } => settle_adopt(
                reflection,
                obs,
                &AdoptSettlementContext {
                    owner_actor: &owner_actor,
                    decision_comment_key: &comment_key,
                    decision_comment_url: decision_url.as_deref(),
                    decision_writers: &writer_logins,
                    decided_at,
                    title: &live_title,
                    body: &live_body,
                },
            )?,
            DecisionCommand::Decline { .. } => settle_decline(
                reflection,
                obs,
                &owner_actor,
                &comment_key,
                decision_url.as_deref(),
                &writer_logins,
                decided_at,
            )?,
        };

        match settled {
            SettleOutcome::Settled => {
                advance_cursor(&mut cursor, &comment_key, updated_at);
                break;
            }
            SettleOutcome::StaleOrAlreadySettled => {
                advance_cursor(&mut cursor, &comment_key, updated_at);
                break;
            }
            SettleOutcome::Retry => {
                blocked = true;
                break;
            }
        }
    }

    let etag_to_save = (!blocked).then_some(new_etag.as_deref()).flatten();
    save_action_cursor_and_validator(
        reflection.session.home(),
        &project_slug,
        &repository,
        pr_number,
        cursor.as_ref(),
        &validator_key,
        etag_to_save,
    )?;
    Ok(blocked)
}

fn verify_live_pull_matches_observation(
    live: &Value,
    obs: &ContributionObservationRecord,
    bar: &ContributionBar,
) -> Option<(String, String)> {
    if live["state"].as_str() != Some("open")
        || live["draft"] == Value::Bool(true)
        || live["merged"] == Value::Bool(true)
    {
        return None;
    }
    let live_head = live["head"]["sha"]
        .as_str()
        .and_then(|s| CommitSha::parse(s).ok())?;
    let live_base_ref = live["base"]["ref"].as_str()?;
    if live_head != obs.head_sha || live_base_ref != obs.target_branch {
        return None;
    }
    let title = live["title"].as_str().unwrap_or_default().to_owned();
    let body = live["body"].as_str().unwrap_or_default().to_owned();
    let digest = comparison_digest(&ComparisonDigestInput {
        repository: &obs.repository,
        pull_number: obs.pull_request,
        head: &obs.head_sha,
        target_branch: live_base_ref,
        merge_base: &obs.comparison_base_sha,
        title: &title,
        body: &body,
        bar,
    });
    if digest != obs.comparison_digest {
        return None;
    }
    Some((title, body))
}

struct AdoptSettlementContext<'a> {
    owner_actor: &'a str,
    decision_comment_key: &'a str,
    decision_comment_url: Option<&'a str>,
    decision_writers: &'a [String],
    decided_at: Timestamp,
    title: &'a str,
    body: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettleOutcome {
    Settled,
    StaleOrAlreadySettled,
    Retry,
}

fn settle_adopt(
    reflection: &mut ReflectionSession<'_>,
    obs: &ContributionObservationRecord,
    ctx: &AdoptSettlementContext<'_>,
) -> Result<SettleOutcome, WorkError> {
    let Some(expected_offer_id) = obs.offer_id.as_deref() else {
        return Ok(SettleOutcome::StaleOrAlreadySettled);
    };
    let hex = machine::random_hex(16).map_err(|source| WorkError::Io {
        path: "/dev/urandom".into(),
        source,
    })?;
    let todo_id = TodoId::parse(&hex)
        .ok_or_else(|| WorkError::refused("a fresh todo identity was not 32 hex digits"))?;
    let pin_ref = adoption_pin_ref(todo_id.as_str());
    let timeout = ComparisonLimits::default().timeout;

    // Prepare isolated Git custody OUTSIDE writer and reflection locks.
    let remote_url = match comparison_remote_url(&reflection.session.project.root, &obs.repository)
    {
        Ok(url) => url,
        Err(err) => {
            tracing::warn!(
                event = "contribution_adopt_remote_unresolved",
                project = %reflection.session.project.slug,
                pull = obs.pull_request,
                error = %err
            );
            return Ok(SettleOutcome::Retry);
        }
    };
    let read_token = reflection
        .session
        .work
        .github
        .contribution_read_token(&obs.repository, reflection.clock.now())
        .ok();
    match git::pin_pull_head_isolated(
        &reflection.session.project.root,
        &remote_url,
        obs.pull_request,
        &obs.head_sha,
        &pin_ref,
        read_token
            .as_deref()
            .map(instrukt_core::github::Credential::token),
        timeout,
    ) {
        Ok(()) => {}
        Err(ComparisonError::HeadMoved { .. }) => {
            return Ok(SettleOutcome::StaleOrAlreadySettled);
        }
        Err(err) => {
            tracing::warn!(
                event = "contribution_adopt_pin_failed",
                project = %reflection.session.project.slug,
                pull = obs.pull_request,
                error = %err
            );
            return Ok(SettleOutcome::Retry);
        }
    }

    // Reload local items and allocate a free slug before the short atomic CAS.
    reflection.session.reload()?;
    let slug = pick_free_contribution_slug(&reflection.session, obs.pull_request, ctx.title)?;
    let content = format_adopted_input(&AdoptedInputParts {
        owner_actor: ctx.owner_actor,
        decision_comment_key: ctx.decision_comment_key,
        decision_comment_url: ctx.decision_comment_url,
        offer_id: expected_offer_id,
        decided_at: ctx.decided_at,
        source_url: &obs.source_url,
        contributor_login: &obs.contributor_login,
        head: &obs.head_sha,
        comparison_base: &obs.comparison_base_sha,
        target_branch: &obs.target_branch,
        title: ctx.title,
        body: ctx.body,
    });
    let input_digest = digest_of(&content);
    let now = reflection.session.now;
    let project_slug = reflection.session.project.slug.clone();
    let branch = format!("{slug}/work");

    let record = build_new_record(NewRecordInit {
        id: todo_id.clone(),
        project: project_slug.clone(),
        slug: slug.clone(),
        kind: TodoKind::Change,
        status: TodoStatus::Active,
        created: now,
        created_by: Actor::GitHub {
            login: ctx.owner_actor.to_owned(),
        },
        human_involved: None,
        content,
        hold: None,
        after: Vec::new(),
        schedule: None,
        catch_up: Default::default(),
        branch: Some(branch),
        adopted_contribution: Some(AdoptedContribution {
            repository: obs.repository.clone(),
            pull_request: obs.pull_request,
            source_url: obs.source_url.clone(),
            offer_id: expected_offer_id.to_owned(),
            comparison_digest: ContentDigest::new(obs.comparison_digest.clone()),
            head: obs.head_sha.clone(),
            comparison_base: obs.comparison_base_sha.clone(),
            target_branch: obs.target_branch.clone(),
            contributor_login: obs.contributor_login.clone(),
            owner_actor: ctx.owner_actor.to_owned(),
            decision_comment_key: ctx.decision_comment_key.to_owned(),
            decision_comment_url: ctx.decision_comment_url.map(str::to_owned),
            decision_writers: ctx.decision_writers.to_vec(),
            decided_at: ctx.decided_at,
            input_digest,
        }),
    });

    let db_path = reflection.session.home().state_db_file();
    let expected_digest = obs.comparison_digest.clone();
    let expected_head = obs.head_sha.clone();
    let expected_base = obs.comparison_base_sha.clone();
    let expected_offer = expected_offer_id.to_owned();
    let repository = obs.repository.clone();
    let pull_request = obs.pull_request;
    let todo_id_str = todo_id.as_str().to_owned();
    let pin_ref_for_tx = pin_ref.clone();

    reflection.session.set_target(&todo_id);
    let committed = reflection.session.commit_with(
        "adopted outside contribution",
        |s| {
            s.items.push(LocalItem {
                record,
                reflection: Default::default(),
            });
            Ok(())
        },
        |tx| {
            let live_offer =
                current_contribution_offer_in_tx(tx, &project_slug, &repository, pull_request)
                    .map_err(|err| WorkError::refused(err.to_string()))?;
            let Some(live_offer) = live_offer else {
                return Err(WorkError::refused(
                    "contribution offer is no longer current",
                ));
            };
            if live_offer.offer_id != expected_offer
                || live_offer.comparison_digest != expected_digest
                || live_offer.head_sha != expected_head
                || live_offer.comparison_base_sha != expected_base
            {
                return Err(WorkError::refused(
                    "contribution offer moved before settlement committed",
                ));
            }
            finalize_adoption_in_tx(
                tx,
                &db_path,
                &FinalizeAdoptionInput {
                    project: &project_slug,
                    repository: &repository,
                    pull_request,
                    todo_id: &todo_id_str,
                    pin_ref: &pin_ref_for_tx,
                    now,
                },
            )
        },
    );

    match committed {
        Ok(()) => {
            tracing::info!(
                event = "contribution_adopted",
                project = %project_slug,
                pull = pull_request,
                todo = %slug,
                todo_id = %todo_id,
                head = %expected_head,
                owner = %ctx.owner_actor
            );
            Ok(SettleOutcome::Settled)
        }
        Err(WorkError::Refused(reason)) => {
            // Reconcile losing/orphan pin by exact commit identity, never
            // releasing a winner's pin.
            let _ = git::delete_pin_ref_if_matching(
                &reflection.session.project.root,
                &pin_ref,
                &obs.head_sha,
                timeout,
            );
            tracing::info!(
                event = "contribution_adopt_cas_rejected",
                project = %project_slug,
                pull = pull_request,
                reason = %reason
            );
            Ok(SettleOutcome::StaleOrAlreadySettled)
        }
        Err(err) => {
            let _ = git::delete_pin_ref_if_matching(
                &reflection.session.project.root,
                &pin_ref,
                &obs.head_sha,
                timeout,
            );
            Err(err)
        }
    }
}

fn settle_decline(
    reflection: &ReflectionSession<'_>,
    obs: &ContributionObservationRecord,
    owner_actor: &str,
    decision_comment_key: &str,
    decision_comment_url: Option<&str>,
    decision_writers: &[String],
    decided_at: Timestamp,
) -> Result<SettleOutcome, WorkError> {
    let Some(expected_offer_id) = obs.offer_id.as_deref() else {
        return Ok(SettleOutcome::StaleOrAlreadySettled);
    };
    let project_slug = &reflection.session.project.slug;
    let db_path = reflection.session.home().state_db_file();
    let now = reflection.session.now;
    let mut db = StateDb::open(reflection.session.home())?;
    let outcome = (|| -> Result<(), WorkError> {
        let tx = db.transaction()?;
        let live_offer =
            current_contribution_offer_in_tx(&tx, project_slug, &obs.repository, obs.pull_request)
                .map_err(|err| WorkError::refused(err.to_string()))?;
        let Some(live_offer) = live_offer else {
            return Err(WorkError::refused(
                "contribution offer is no longer current",
            ));
        };
        if live_offer.offer_id != expected_offer_id
            || live_offer.comparison_digest != obs.comparison_digest
            || live_offer.head_sha != obs.head_sha
        {
            return Err(WorkError::refused(
                "contribution offer moved before decline committed",
            ));
        }
        insert_decline_settlement_in_tx(
            &tx,
            &db_path,
            &DeclineSettlementInput {
                project: project_slug,
                repository: &obs.repository,
                pull_request: obs.pull_request,
                offer_id: expected_offer_id,
                comparison_digest: &obs.comparison_digest,
                head_sha: &obs.head_sha,
                comparison_base_sha: &obs.comparison_base_sha,
                target_branch: &obs.target_branch,
                source_url: &obs.source_url,
                contributor_login: &obs.contributor_login,
                owner_actor,
                decision_comment_key,
                decision_comment_url,
                decision_writers,
                decided_at,
                now,
            },
        )?;
        tx.commit()
            .map_err(instrukt_core::state_db::StateDbError::sqlite(&db_path))?;
        Ok(())
    })();
    match outcome {
        Ok(()) => {
            tracing::info!(
                event = "contribution_declined",
                project = %project_slug,
                pull = obs.pull_request,
                head = %obs.head_sha,
                owner = %owner_actor
            );
            Ok(SettleOutcome::Settled)
        }
        Err(WorkError::Refused(reason)) => {
            tracing::info!(
                event = "contribution_decline_cas_rejected",
                project = %project_slug,
                pull = obs.pull_request,
                reason = %reason
            );
            Ok(SettleOutcome::StaleOrAlreadySettled)
        }
        Err(err) => Err(err),
    }
}

fn cursor_covers(cur: &ActionCursor, updated_at: &str, comment_key: &str) -> bool {
    match compare_entry_timestamps(updated_at, &cur.last_comment_at) {
        Ordering::Less => true,
        Ordering::Greater => false,
        Ordering::Equal => match (
            CommentKey::parse(comment_key),
            CommentKey::parse(&cur.last_comment_key),
        ) {
            (Some(a), Some(b)) => a <= b,
            _ => comment_key <= cur.last_comment_key.as_str(),
        },
    }
}

fn advance_cursor(cursor: &mut Option<ActionCursor>, comment_key: &str, updated_at: &str) {
    let should_advance = match cursor {
        None => true,
        Some(cur) => !cursor_covers(cur, updated_at, comment_key),
    };
    if should_advance {
        *cursor = Some(ActionCursor {
            last_comment_key: comment_key.to_owned(),
            last_comment_at: updated_at.to_owned(),
        });
    }
}

/// Initial local-commit placement selected for an adopted contribution todo
/// before `phase_base` (`project/instrukt/spec/domain/work`, "Outside contributions").
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AdoptedPlacement {
    pub from: String,
    pub base: CommitSha,
    pub resolution: WorktreeResolution,
}

/// Selects initial `WorktreeResolution::LocalCommit` placement from an adopted
/// todo's provenance and custody pin before `phase_base` runs.
///
/// Returns `Ok(None)` for ordinary non-adopted todos, or when placement was
/// already confirmed (`pin_released_at` recorded) and a published remote work
/// branch `refs/remotes/origin/<branch>` is present to continue from.
pub(super) fn select_adopted_placement(
    home: &Home,
    project: &ProjectRef,
    record: &TodoRecord,
    branch: &str,
) -> Result<Option<AdoptedPlacement>, WorkError> {
    let Some(adopted) = &record.adopted_contribution else {
        return Ok(None);
    };
    let settlement = load_settlement_for_todo(home, record.id.as_str())?;
    let already_confirmed = settlement
        .as_ref()
        .is_some_and(|row| row.pin_released_at.is_some());
    if already_confirmed
        && git::succeeds(
            &project.root,
            [
                "show-ref",
                "--verify",
                "--quiet",
                &format!("refs/remotes/origin/{branch}"),
            ],
        )?
    {
        return Ok(None);
    }
    let resolved = git::run(
        &project.root,
        [
            "rev-parse",
            "--verify",
            &format!("{}^{{commit}}", adopted.head),
        ],
    )
    .map_err(|err| {
        WorkError::refused(format!(
            "adopted commit `{}` is not reachable in {}: {err}",
            adopted.head,
            project.root.display()
        ))
    })?;
    if resolved.trim() != adopted.head.as_str() {
        return Err(WorkError::refused(format!(
            "adopted commit `{}` resolved unexpectedly to `{}`",
            adopted.head,
            resolved.trim()
        )));
    }
    if let Some(pin_ref) = settlement
        .as_ref()
        .filter(|row| row.pin_released_at.is_none())
        .and_then(|row| row.pin_ref.as_deref())
    {
        let pinned = git::run(&project.root, ["rev-parse", "--verify", pin_ref]).map_err(|_| {
            WorkError::refused(format!(
                "adopted custody pin `{pin_ref}` is missing before initial placement"
            ))
        })?;
        if pinned.trim() != adopted.head.as_str() {
            return Err(WorkError::refused(format!(
                "adopted custody pin `{pin_ref}` points to `{}` instead of `{}`",
                pinned.trim(),
                adopted.head
            )));
        }
    }
    Ok(Some(AdoptedPlacement {
        from: adopted.head.to_string(),
        base: adopted.head.clone(),
        resolution: WorktreeResolution::LocalCommit,
    }))
}

/// Independently verifies that a deliberate initial placement worktree sits on
/// the exact clean adopted commit (`HEAD == branch == expected`, clean working
/// tree, registered worktree of `project_root`).
pub(super) fn verify_adopted_worktree_exact(
    project_root: &Path,
    worktree: &Path,
    branch: &str,
    expected: &CommitSha,
) -> Result<(), WorkError> {
    if !git::registered_worktree(project_root, worktree, branch)? {
        return Err(WorkError::refused(format!(
            "worktree `{}` is not a registered checkout of branch `{branch}`",
            worktree.display()
        )));
    }
    let wt_head = git::run(worktree, ["rev-parse", "--verify", "HEAD^{commit}"])?;
    if wt_head.trim() != expected.as_str() {
        return Err(WorkError::refused(format!(
            "initial adopted placement requires exact commit `{expected}`, found `{}`",
            wt_head.trim()
        )));
    }
    let branch_head = git::run(
        project_root,
        [
            "rev-parse",
            "--verify",
            &format!("refs/heads/{branch}^{{commit}}"),
        ],
    )?;
    if branch_head.trim() != expected.as_str() {
        return Err(WorkError::refused(format!(
            "branch `{branch}` points to `{}` instead of adopted commit `{expected}`",
            branch_head.trim()
        )));
    }
    if !git::run(worktree, ["status", "--porcelain=v1"])?.is_empty() {
        return Err(WorkError::refused(
            "initial adopted placement requires a clean worktree",
        ));
    }
    Ok(())
}

/// Releases the private custody pin `refs/instrukt/adopted/<todo-id>` only
/// after durable confirmation that `<branch>` (and `worktree`, when supplied)
/// preserves the adopted commit. Safe to call repeatedly to reconcile
/// interrupted cleanup.
pub(super) fn release_adopted_pin_if_confirmed(
    home: &Home,
    project: &ProjectRef,
    record: &TodoRecord,
    branch: &str,
    worktree: Option<&Path>,
    now: Timestamp,
) -> Result<(), WorkError> {
    let Some(adopted) = &record.adopted_contribution else {
        return Ok(());
    };
    let Some(settlement) = load_settlement_for_todo(home, record.id.as_str())? else {
        return Ok(());
    };
    if settlement.pin_released_at.is_some() {
        return Ok(());
    }
    if let Some(wt) = worktree
        && !git::registered_worktree(&project.root, wt, branch)?
    {
        return Ok(());
    }
    let branch_ref = format!("refs/heads/{branch}");
    if !git::succeeds(
        &project.root,
        [
            "merge-base",
            "--is-ancestor",
            adopted.head.as_str(),
            branch_ref.as_str(),
        ],
    )? {
        return Ok(());
    }
    if let Some(pin_ref) = settlement.pin_ref.as_deref() {
        git::delete_pin_ref_if_matching(
            &project.root,
            pin_ref,
            &adopted.head,
            std::time::Duration::from_secs(30),
        )
        .map_err(|err| WorkError::refused(err.to_string()))?;
    }
    mark_pin_released(home, record.id.as_str(), now)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work::TodoRecord;
    use instrukt_core::home::Home;
    use instrukt_core::ids::{ProjectSlug, TodoSlug};

    const HEAD_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const BASE_A: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    #[test]
    fn standalone_decision_command_parser_accepts_only_exact_forms()
    -> Result<(), Box<dyn std::error::Error>> {
        let head = CommitSha::parse(HEAD_A)?;
        assert_eq!(
            parse_decision_command(&format!("  adopt {HEAD_A} offer1234  ")),
            Some(DecisionCommand::Adopt {
                head: head.clone(),
                offer_id: "offer1234".into(),
            })
        );
        assert_eq!(
            parse_decision_command(&format!("decline {HEAD_A} deadbeef")),
            Some(DecisionCommand::Decline {
                head,
                offer_id: "deadbeef".into(),
            })
        );
        for invalid in [
            "",
            "   ",
            &format!("@instrukt-bot adopt {HEAD_A} offer1234"),
            &format!("adopt {HEAD_A} offer1234 please"),
            &format!("please adopt {HEAD_A} offer1234"),
            &format!("adopt {HEAD_A} offer1234\nsecond line"),
            &format!("ADOPT {HEAD_A} offer1234"),
            "adopt notasha offer1234",
            &format!("adopt {HEAD_A} offer@bad"),
            &format!("> quote\nadopt {HEAD_A} offer1234"),
        ] {
            assert_eq!(
                parse_decision_command(invalid),
                None,
                "must reject non-standalone command: {invalid:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn duplicate_settlement_is_rejected_on_real_sqlite() -> Result<(), Box<dyn std::error::Error>> {
        let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new())?;
        let home = Home::at_user_home(dir.path().to_path_buf());
        let project = ProjectSlug::parse("demo")?;
        let head = CommitSha::parse(HEAD_A)?;
        let base = CommitSha::parse(BASE_A)?;
        let now: Timestamp = "2026-12-17T12:00:00Z".parse()?;
        let db_path = home.state_db_file();

        let make_record =
            |id_hex: &str, slug: &str| -> Result<TodoRecord, Box<dyn std::error::Error>> {
                Ok(build_new_record(NewRecordInit {
                    id: TodoId::parse(id_hex).ok_or("valid id")?,
                    project: project.clone(),
                    slug: TodoSlug::parse(slug)?,
                    kind: TodoKind::Change,
                    status: TodoStatus::Active,
                    created: now,
                    created_by: Actor::GitHub {
                        login: "owner-alice".into(),
                    },
                    human_involved: None,
                    content: "adopted content".into(),
                    hold: None,
                    after: Vec::new(),
                    schedule: None,
                    catch_up: Default::default(),
                    branch: Some(format!("{slug}/work")),
                    adopted_contribution: Some(AdoptedContribution {
                        repository: "acme/demo".into(),
                        pull_request: 7,
                        source_url: "https://github.test/acme/demo/pull/7".into(),
                        offer_id: "offer1".into(),
                        comparison_digest: ContentDigest::new("digest1"),
                        head: head.clone(),
                        comparison_base: base.clone(),
                        target_branch: "main".into(),
                        contributor_login: "outsider".into(),
                        owner_actor: "owner-alice".into(),
                        decision_comment_key: "issue-comment:55".into(),
                        decision_comment_url: None,
                        decision_writers: vec!["owner-alice".into()],
                        decided_at: now,
                        input_digest: digest_of("adopted content"),
                    }),
                }))
            };

        let mut db = StateDb::open(&home)?;
        let rec1 = make_record("11111111111111111111111111111111", "pr-7-first")?;
        let rec2 = make_record("22222222222222222222222222222222", "pr-7-second")?;

        // First adoption commits cleanly.
        {
            let tx = db.transaction()?;
            super::super::_store_contributions::save_adopted_contribution(&tx, &db_path, &rec1)?;
            tx.commit()?;
        }

        // Re-saving the SAME adopted todo is idempotent.
        {
            let tx = db.transaction()?;
            super::super::_store_contributions::save_adopted_contribution(&tx, &db_path, &rec1)?;
            tx.commit()?;
        }

        // A second adoption for the same PR with a different todo_id is refused.
        let dup_adopt = {
            let tx = db.transaction()?;
            super::super::_store_contributions::save_adopted_contribution(&tx, &db_path, &rec2)
        };
        assert!(
            matches!(dup_adopt, Err(WorkError::Refused(_))),
            "duplicate adoption must be refused: {dup_adopt:?}"
        );

        // A decline for the already-adopted PR is also refused.
        let dup_decline = {
            let tx = db.transaction()?;
            insert_decline_settlement_in_tx(
                &tx,
                &db_path,
                &DeclineSettlementInput {
                    project: &project,
                    repository: "acme/demo",
                    pull_request: 7,
                    offer_id: "offer1",
                    comparison_digest: "digest1",
                    head_sha: &head,
                    comparison_base_sha: &base,
                    target_branch: "main",
                    source_url: "https://github.test/acme/demo/pull/7",
                    contributor_login: "outsider",
                    owner_actor: "owner-alice",
                    decision_comment_key: "issue-comment:56",
                    decision_comment_url: None,
                    decision_writers: &["owner-alice".into()],
                    decided_at: now,
                    now,
                },
            )
        };
        assert!(
            matches!(dup_decline, Err(WorkError::Refused(_))),
            "decline after adopt must be refused: {dup_decline:?}"
        );
        Ok(())
    }
}
