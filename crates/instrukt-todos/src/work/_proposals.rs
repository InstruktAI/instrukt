//! Work's GitHub boundary for company knowledge proposals
//! (`project/instrukt/spec/domain/work`, knowledge proposals): whether a
//! commit heads any pull request, and opening a proposal's pull request
//! under the proposal credential, asking first so that a repeated tick or a
//! crash between the two calls never opens a second one. The runner decides
//! when.

use instrukt_core::git;
use instrukt_core::ids::CommitSha;
use instrukt_runner::interfaces::{ProposalAnswer, ProposalOpening, ProposalPull};
use jiff::Timestamp;
use serde_json::json;

use super::{GitHubAccess, GitHubError};

/// Maps a [`GitHubError`] onto [`ProposalAnswer::CannotAsk`] for temporary
/// unavailability (sharing [`GitHubError::is_temporary_unavailability`] with
/// `classify_for_gate`) or [`ProposalAnswer::Refused`] with redacted text.
pub(super) fn classify_github_error<T>(error: GitHubError) -> ProposalAnswer<T> {
    let finding = redact_finding(&error.to_string());
    if error.is_temporary_unavailability() {
        ProposalAnswer::CannotAsk(finding)
    } else {
        ProposalAnswer::Refused(finding)
    }
}

fn redact_finding(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (idx, word) in text.split_whitespace().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        let trimmed = word
            .trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | ',' | ';' | '"' | '\''));
        if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            let safe = instrukt_outside::http::redact_url(trimmed);
            out.push_str(&word.replace(trimmed, &safe));
        } else if trimmed.starts_with("ghp_")
            || trimmed.starts_with("gho_")
            || trimmed.starts_with("ghs_")
            || trimmed.starts_with("github_pat_")
        {
            out.push_str("<redacted>");
        } else {
            out.push_str(word);
        }
    }
    out
}

/// Whether any pull request of `repository`, open or closed, has `head` as
/// its head commit.
pub(super) fn heads_pull(
    access: &GitHubAccess,
    repository: &str,
    head: &CommitSha,
    clock: &dyn Fn() -> Timestamp,
) -> ProposalAnswer<bool> {
    let gh = match access.proposal_client(repository, clock) {
        Ok(gh) => gh,
        Err(error) => return classify_github_error(error.into()),
    };
    let pulls = match gh.list(&format!("/commits/{head}/pulls")) {
        Ok(pulls) => pulls,
        Err(error) => return classify_github_error(error),
    };
    ProposalAnswer::Answered(
        pulls
            .iter()
            .any(|pull| pull["head"]["sha"].as_str() == Some(head.as_str())),
    )
}

/// Opens `proposal`'s pull request, unless one with its branch as head is
/// open: a fixed-wording title naming the branch, and a body of fixed words
/// followed by the commits' messages in a fenced block.
pub(super) fn open(
    access: &GitHubAccess,
    proposal: &ProposalPull<'_>,
    clock: &dyn Fn() -> Timestamp,
) -> ProposalAnswer<ProposalOpening> {
    let gh = match access.proposal_client(proposal.repository, clock) {
        Ok(gh) => gh,
        Err(error) => return classify_github_error(error.into()),
    };
    let owner = proposal.repository.split('/').next().unwrap_or_default();
    let head = super::_reflect::encode(&format!("{owner}:{}", proposal.branch));
    let open = match gh.list(&format!("/pulls?head={head}&state=open")) {
        Ok(open) => open,
        Err(error) => return classify_github_error(error),
    };
    if !open.is_empty() {
        return ProposalAnswer::Answered(ProposalOpening::AlreadyOpen);
    }
    let range = format!("{}..{}", proposal.canonical, proposal.head);
    let messages = match git::run(proposal.root, ["log", "--format=%B", range.as_str()]) {
        Ok(messages) => messages,
        Err(error) => return ProposalAnswer::CannotAsk(redact_finding(&error.to_string())),
    };
    let body = format!(
        "This change to the company's knowledge was asked of the company's agent by an administrator of the company. Its commits:\n\n{}\n",
        instrukt_core::docs::fenced(&messages)
    );
    let created = match gh.post(
        "/pulls",
        &json!({
            "title": format!("Knowledge proposal: {}", proposal.branch),
            "head": proposal.branch,
            "base": proposal.base,
            "body": body,
        }),
    ) {
        Ok(created) => created,
        Err(error) => return classify_github_error(error),
    };
    match created["number"].as_u64() {
        Some(number) => ProposalAnswer::Answered(ProposalOpening::Opened(number)),
        None => ProposalAnswer::Refused(
            "GitHub answered the opening without a pull request number".to_owned(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use instrukt_core::github::AppError;

    use super::*;

    #[test]
    fn temporary_unavailability_maps_to_cannot_ask_and_refusals_to_refused() {
        let cannot_ask = [
            GitHubError::Unreachable("connection reset".into()),
            GitHubError::RateLimited { until: None },
            GitHubError::Status {
                method: "POST",
                path: "/pulls".into(),
                status: 500,
                message: "internal".into(),
            },
            GitHubError::Status {
                method: "POST",
                path: "/pulls".into(),
                status: 502,
                message: "bad gateway".into(),
            },
            GitHubError::Status {
                method: "POST",
                path: "/pulls".into(),
                status: 503,
                message: "service unavailable".into(),
            },
            GitHubError::App(AppError::Unreachable),
            GitHubError::App(AppError::RateLimited { until: None }),
        ];
        for err in cannot_ask {
            assert!(
                matches!(
                    classify_github_error::<()>(err),
                    ProposalAnswer::CannotAsk(_)
                ),
                "expected CannotAsk"
            );
        }

        let refused = [
            GitHubError::Status {
                method: "POST",
                path: "/pulls".into(),
                status: 422,
                message: "validation failed".into(),
            },
            GitHubError::Unauthorized { status: 401 },
            GitHubError::Unauthorized { status: 403 },
            GitHubError::NotFound {
                path: "/pulls".into(),
            },
            GitHubError::Invalid {
                method: "POST",
                path: "/pulls".into(),
                status: 422,
                detail: "invalid branch".into(),
            },
            GitHubError::Decode {
                path: "/pulls".into(),
                message: "bad json".into(),
            },
            GitHubError::Refused {
                status: 403,
                message: "forbidden".into(),
            },
            GitHubError::App(AppError::Setup("missing key".into())),
            GitHubError::App(AppError::Refused {
                operation: "token".into(),
                status: 403,
            }),
        ];
        for err in refused {
            assert!(
                matches!(classify_github_error::<()>(err), ProposalAnswer::Refused(_)),
                "expected Refused"
            );
        }
    }
}
