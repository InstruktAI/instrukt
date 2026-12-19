//! GitHub API reads, status/comment publication, and owner-verified decision
//! comment scanning for contributor pull-request intake.
//!
//! Never posts private screening reasons or assessment prose publicly on GitHub.

use std::collections::BTreeMap;

use instrukt_core::ids::CommitSha;
use serde_json::{Value, json};

use super::_mechanical::{
    CONTRIBUTOR_BAR_STATUS_CONTEXT, FINDINGS_COMMENT_MARK, ProposalSnapshot, PullFile,
    Stage1Evaluation, Stage1Status, format_findings_comment, format_status_description,
};
use super::_store::DecisionKind;
use crate::work::_github::{GitHub, GitHubError};
use crate::work::_github_surfaces::{CollaboratorRole, CommentKey, ensure_roles, is_project_owner};

/// Maximum number of `/pulls/{n}/files` pages read for one outside PR.
/// Approved limit is 20 files; reading 2 pages (200 files) is plenty to detect
/// both size violations and protected paths without unbounded pagination.
const MAX_PR_FILES_PAGES: usize = 2;
const PR_FILES_PER_PAGE: usize = 100;

/// Verified owner decision command read from a GitHub comment on an outside PR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedOwnerCommand {
    pub decision: DecisionKind,
    pub head_sha: CommitSha,
    pub owner_login: String,
    pub comment_key: CommentKey,
    pub comment_url: String,
    pub reason: Option<String>,
}

/// Reads a coherent snapshot of PR `#pr_number` and its changed files from GitHub,
/// verifying that the PR is still open and its live head matches `expected_head`.
pub fn fetch_pr_snapshot(
    gh: &GitHub,
    pr_number: u64,
    expected_head: &CommitSha,
) -> Result<Option<ProposalSnapshot>, GitHubError> {
    let pr_path = format!("/pulls/{pr_number}");
    let pr = gh.read(&pr_path)?;
    if pr["state"].as_str() != Some("open") || pr["draft"].as_bool() == Some(true) {
        return Ok(None);
    }
    let Some(head_sha) = pr["head"]["sha"].as_str() else {
        return Ok(None);
    };
    if head_sha != expected_head.as_str() {
        // Head changed during observation; next listing observes the new head.
        return Ok(None);
    }
    let base_sha = pr["base"]["sha"].as_str().unwrap_or_default().to_owned();
    let title = pr["title"].as_str().unwrap_or_default().to_owned();
    let body = pr["body"].as_str().unwrap_or_default().to_owned();
    let author_login = pr["user"]["login"].as_str().unwrap_or("unknown").to_owned();
    let html_url = pr["html_url"].as_str().unwrap_or_default().to_owned();
    let total_additions = pr["additions"].as_u64().unwrap_or(0);
    let total_deletions = pr["deletions"].as_u64().unwrap_or(0);
    let total_changed_files = pr["changed_files"].as_u64().unwrap_or(0);

    let mut files = Vec::new();
    let mut provider_incomplete = false;
    for page in 1..=MAX_PR_FILES_PAGES {
        let path = format!("/pulls/{pr_number}/files?per_page={PR_FILES_PER_PAGE}&page={page}");
        let page_val = gh.read(&path)?;
        let Some(arr) = page_val.as_array() else {
            return Err(GitHubError::Decode {
                path,
                message: "expected JSON array of pull request files".to_owned(),
            });
        };
        for item in arr {
            let Some(filename) = item["filename"].as_str() else {
                provider_incomplete = true;
                continue;
            };
            files.push(PullFile {
                filename: filename.to_owned(),
                previous_filename: item["previous_filename"].as_str().map(str::to_owned),
                status: item["status"].as_str().unwrap_or("modified").to_owned(),
                additions: item["additions"].as_u64().unwrap_or(0),
                deletions: item["deletions"].as_u64().unwrap_or(0),
                patch: item["patch"].as_str().map(str::to_owned),
            });
        }
        if arr.len() < PR_FILES_PER_PAGE {
            break;
        }
        if page == MAX_PR_FILES_PAGES && (files.len() as u64) < total_changed_files {
            provider_incomplete = true;
        }
    }

    // Re-read PR head? GitHub's /pulls/{n}/files corresponds to current PR head;
    // verify aggregate counts match unless truncated above.
    Ok(Some(ProposalSnapshot {
        pr_number,
        head_sha: head_sha.to_owned(),
        base_sha,
        title,
        body,
        author_login,
        html_url,
        total_additions,
        total_deletions,
        total_changed_files,
        files,
        provider_incomplete,
    }))
}

/// Publishes the required `instrukt/contributor-bar` commit status (as the
/// reviewer App) and, on failure/incomplete, posts or updates one fixed
/// findings comment on the PR linking `target_url` to that comment.
/// Returns the findings comment ID when one was posted/updated.
pub fn publish_stage1_status(
    reviewer_gh: &GitHub,
    pr_number: u64,
    head_sha: &CommitSha,
    eval: &Stage1Evaluation,
    existing_comment_id: Option<u64>,
) -> Result<Option<u64>, GitHubError> {
    let (state, comment_id, target_url) = match eval.status {
        Stage1Status::Passed => ("success", existing_comment_id, None),
        Stage1Status::Failed | Stage1Status::Incomplete => {
            let body = format_findings_comment(head_sha.as_str(), eval);
            let (cid, url) = upsert_findings_comment(
                reviewer_gh,
                pr_number,
                head_sha.as_str(),
                &body,
                existing_comment_id,
            )?;
            ("failure", Some(cid), url)
        }
    };
    let description = format_status_description(eval);
    let mut payload = json!({
        "state": state,
        "context": CONTRIBUTOR_BAR_STATUS_CONTEXT,
        "description": description,
    });
    if let Some(url) = target_url {
        payload["target_url"] = Value::String(url);
    }
    reviewer_gh.post(&format!("/statuses/{head_sha}"), &payload)?;
    Ok(comment_id)
}

/// Publishes an inapplicable `instrukt/contributor-bar: success` status on
/// trusted/candidate heads for opted-in projects so branch protection requiring
/// `instrukt/contributor-bar` never blocks ordinary deliveries.
pub(crate) fn publish_not_outside_status(
    reviewer_gh: &GitHub,
    commit: &CommitSha,
) -> Result<(), GitHubError> {
    let payload = json!({
        "state": "success",
        "context": CONTRIBUTOR_BAR_STATUS_CONTEXT,
        "description": "Not an outside contribution",
    });
    reviewer_gh.post(&format!("/statuses/{commit}"), &payload)?;
    Ok(())
}

fn upsert_findings_comment(
    gh: &GitHub,
    pr_number: u64,
    head_sha: &str,
    body: &str,
    existing_comment_id: Option<u64>,
) -> Result<(u64, Option<String>), GitHubError> {
    if let Some(cid) = existing_comment_id {
        let updated = gh.patch(&format!("/issues/comments/{cid}"), &json!({ "body": body }))?;
        let url = updated["html_url"].as_str().map(str::to_owned);
        return Ok((cid, url));
    }
    // Check for an existing findings comment for this head before creating a duplicate.
    let marker = format!("{FINDINGS_COMMENT_MARK}{head_sha}");
    if let Ok(Value::Array(comments)) =
        gh.read(&format!("/issues/{pr_number}/comments?per_page=100"))
        && let Some(found) = comments
            .iter()
            .find(|c| c["body"].as_str().is_some_and(|b| b.contains(&marker)))
        && let Some(cid) = found["id"].as_u64()
    {
        let updated = gh.patch(&format!("/issues/comments/{cid}"), &json!({ "body": body }))?;
        let url = updated["html_url"].as_str().map(str::to_owned);
        return Ok((cid, url));
    }
    let created = gh.post(
        &format!("/issues/{pr_number}/comments"),
        &json!({ "body": body }),
    )?;
    let cid = created["id"].as_u64().ok_or_else(|| GitHubError::Decode {
        path: format!("/issues/{pr_number}/comments"),
        message: "created findings comment missing id".to_owned(),
    })?;
    let url = created["html_url"].as_str().map(str::to_owned);
    Ok((cid, url))
}

/// Parses an explicit owner decision command addressed to `@<handle>` in a PR
/// comment:
/// - `@<handle> adopt <40-hex-sha>`
/// - `@<handle> decline <40-hex-sha> [optional reason]`
///
/// Pure mechanical parser; caller MUST verify owner standing and edit history
/// before honoring the command.
pub fn parse_owner_command(
    body: &str,
    handle: &str,
) -> Option<(DecisionKind, CommitSha, Option<String>)> {
    let mention = format!("@{}", handle.trim_start_matches('@').to_ascii_lowercase());
    for raw_line in body.lines() {
        let line = raw_line.trim();
        let lower = line.to_ascii_lowercase();
        let Some(pos) = lower.find(&mention) else {
            continue;
        };
        // Require start of line or whitespace before mention.
        if pos > 0 && !line[..pos].ends_with(char::is_whitespace) {
            continue;
        }
        let after = line[pos + mention.len()..].trim();
        let mut parts = after.split_whitespace();
        let Some(verb) = parts.next().map(str::to_ascii_lowercase) else {
            continue;
        };
        let Some(sha_raw) = parts.next() else {
            continue;
        };
        let Ok(head_sha) = CommitSha::parse(sha_raw) else {
            continue;
        };
        let decision = match verb.as_str() {
            "adopt" => DecisionKind::Adopted,
            "decline" => DecisionKind::Declined,
            _ => continue,
        };
        let rest_start = after
            .find(sha_raw)
            .map(|idx| idx + sha_raw.len())
            .unwrap_or(after.len());
        let reason_raw = after[rest_start..].trim();
        let reason = (!reason_raw.is_empty()).then(|| reason_raw.to_owned());
        return Some((decision, head_sha, reason));
    }
    None
}

/// Scans comments on an assessed, undecided outside PR for the newest verified
/// project-owner command targeting `expected_head` posted after `assessed_at`.
///
/// Reuses `_github_surfaces` (`is_project_owner` + `fetch_comment_writers`) so
/// non-owners, bots, and comments edited by any non-owner are strictly ignored.
pub fn find_verified_owner_command(
    gh: &GitHub,
    pr_number: u64,
    expected_head: &CommitSha,
    author_handle: &str,
    configured_approvers: &[String],
    assessed_at: &str,
) -> Result<Option<VerifiedOwnerCommand>, GitHubError> {
    let path = format!("/issues/{pr_number}/comments?per_page=100");
    let Value::Array(comments) = gh.read(&path)? else {
        return Ok(None);
    };
    let mut role_cache: BTreeMap<String, CollaboratorRole> = BTreeMap::new();
    let mut verified: Option<VerifiedOwnerCommand> = None;

    for item in &comments {
        let Some(comment_id) = item["id"].as_u64() else {
            continue;
        };
        let Some(body) = item["body"].as_str() else {
            continue;
        };
        let Some((decision, sha, reason)) = parse_owner_command(body, author_handle) else {
            continue;
        };
        if &sha != expected_head {
            continue;
        }
        // Require the comment to be written/updated after assessment became available.
        let effective_at = item["updated_at"]
            .as_str()
            .or_else(|| item["created_at"].as_str())
            .unwrap_or_default();
        if !assessed_at.is_empty() && effective_at < assessed_at {
            continue;
        }
        let author_login = item["user"]["login"].as_str().unwrap_or_default();
        let author_is_bot = item["user"]["type"].as_str() == Some("Bot");
        if author_login.is_empty() || author_is_bot {
            continue;
        }
        let node_id = item["node_id"].as_str().unwrap_or_default();
        // Verify original author AND every editor via GraphQL edit history.
        let writers = if !node_id.is_empty() {
            match gh.fetch_comment_writers(node_id) {
                Ok(writers) if !writers.is_empty() => writers,
                _ => continue,
            }
        } else {
            continue;
        };
        if writers.iter().any(|w| w.is_bot) {
            continue;
        }
        if ensure_roles(gh, &writers, &mut role_cache).is_err() {
            continue;
        }
        let all_owners = writers.iter().all(|w| {
            role_cache
                .get(&w.login.to_ascii_lowercase())
                .is_some_and(|role| is_project_owner(role, &w.login, configured_approvers))
        });
        if !all_owners {
            continue;
        }
        let comment_url = item["html_url"].as_str().unwrap_or_default().to_owned();
        verified = Some(VerifiedOwnerCommand {
            decision,
            head_sha: sha,
            owner_login: author_login.to_owned(),
            comment_key: CommentKey::IssueComment(comment_id),
            comment_url,
            reason,
        });
    }
    Ok(verified)
}

/// Posts the adoption continuation link on the outside PR (keeping it open).
pub fn post_adoption_comment(
    gh: &GitHub,
    pr_number: u64,
    head_sha: &CommitSha,
    todo_slug: &str,
    todo_issue_url: Option<&str>,
) -> Result<(), GitHubError> {
    let short_sha = &head_sha.as_str()[..12];
    let location = match todo_issue_url {
        Some(url) => format!("todo `{todo_slug}` ({url})"),
        None => format!("todo `{todo_slug}` (branch `{todo_slug}/work`)"),
    };
    let body = format!(
        "Adopted commit `{short_sha}` into {location}.\n\n\
         Work continues there through the project's review, verification, and integration lifecycle (preserving commit authorship). \
         This pull request remains open until delivery; later pushes to this fork reach nothing."
    );
    gh.post(
        &format!("/issues/{pr_number}/comments"),
        &json!({ "body": body }),
    )?;
    Ok(())
}

/// Posts the owner's decline decision and closes the outside PR.
pub fn post_decline_and_close(
    gh: &GitHub,
    pr_number: u64,
    owner_actor: Option<&str>,
    reason: Option<&str>,
) -> Result<(), GitHubError> {
    let who = match owner_actor.map(str::trim).filter(|a| !a.is_empty()) {
        Some(actor) => format!("project owner `{actor}`"),
        None => "a project owner".to_owned(),
    };
    let body = match reason.map(str::trim).filter(|r| !r.is_empty()) {
        Some(reason) => format!("Declined by {who}: {reason}\n\nClosing this pull request."),
        None => format!("Declined by {who}. Closing this pull request."),
    };
    gh.post(
        &format!("/issues/{pr_number}/comments"),
        &json!({ "body": body }),
    )?;
    let _ = gh.patch(
        &format!("/pulls/{pr_number}"),
        &json!({ "state": "closed" }),
    )?;
    Ok(())
}

/// Posts the delivered change link and closes the adopted outside PR
/// idempotently (tolerating an already-closed or indirectly merged PR).
pub fn post_delivery_and_close(
    gh: &GitHub,
    pr_number: u64,
    pr_url: &str,
    repository: &str,
    todo_slug: &str,
    delivered_commit: &str,
) -> Result<(), GitHubError> {
    let short = &delivered_commit[..delivered_commit.len().min(12)];
    let repo_web_base = pr_url
        .split_once("/pull/")
        .map(|(prefix, _)| prefix.trim_end_matches('/').to_owned())
        .filter(|prefix| !prefix.is_empty())
        .unwrap_or_else(|| format!("https://github.com/{repository}"));
    let commit_url = format!("{repo_web_base}/commit/{delivered_commit}");
    let body = format!(
        "Delivered via adopted todo `{todo_slug}` at [`{short}`]({commit_url}). Closing this pull request."
    );
    gh.post(
        &format!("/issues/{pr_number}/comments"),
        &json!({ "body": body }),
    )?;
    // Close idempotently; GitHub returns 200 on already-closed PRs and may
    // return 422 if indirectly merged, which we treat as already closed.
    match gh.patch(
        &format!("/pulls/{pr_number}"),
        &json!({ "state": "closed" }),
    ) {
        Ok(_) => Ok(()),
        Err(GitHubError::Invalid { status: 422, .. } | GitHubError::Status { status: 422, .. }) => {
            Ok(())
        }
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_adopt_and_decline_commands_with_exact_sha() {
        let sha = "a".repeat(40);
        let (dec, parsed_sha, reason) = parse_owner_command(
            &format!("@instruktai-author adopt {sha}"),
            "instruktai-author",
        )
        .unwrap();
        assert_eq!(dec, DecisionKind::Adopted);
        assert_eq!(parsed_sha.as_str(), sha);
        assert_eq!(reason, None);

        let (dec2, parsed_sha2, reason2) = parse_owner_command(
            &format!("Thanks for the proposal.\n@instruktai-author decline {sha} out of scope"),
            "instruktai-author",
        )
        .unwrap();
        assert_eq!(dec2, DecisionKind::Declined);
        assert_eq!(parsed_sha2.as_str(), sha);
        assert_eq!(reason2.as_deref(), Some("out of scope"));
    }

    #[test]
    fn rejects_short_sha_or_unknown_verb() {
        assert!(
            parse_owner_command("@instruktai-author adopt abcdef1", "instruktai-author").is_none()
        );
        assert!(
            parse_owner_command(
                &format!("@instruktai-author merge {}", "a".repeat(40)),
                "instruktai-author"
            )
            .is_none()
        );
    }

    #[test]
    fn parses_command_on_later_line_after_mention_without_verb() {
        let sha = "b".repeat(40);
        let body = format!("cc @instruktai-author\n@instruktai-author adopt {sha}");
        let (dec, parsed_sha, reason) = parse_owner_command(&body, "instruktai-author").unwrap();
        assert_eq!(dec, DecisionKind::Adopted);
        assert_eq!(parsed_sha.as_str(), sha);
        assert_eq!(reason, None);
    }
}
