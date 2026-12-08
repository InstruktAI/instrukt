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
    let finding = instrukt_outside::http::redact_text(&error.to_string());
    if error.is_temporary_unavailability() {
        ProposalAnswer::CannotAsk(finding)
    } else {
        ProposalAnswer::Refused(finding)
    }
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
        Err(error) => {
            return ProposalAnswer::CannotAsk(instrukt_outside::http::redact_text(
                &error.to_string(),
            ));
        }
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
    fn unreachable_github_error_maps_to_cannot_ask() {
        assert!(matches!(
            classify_github_error::<()>(GitHubError::Unreachable("connection reset".into())),
            ProposalAnswer::CannotAsk(_)
        ));
    }

    #[test]
    fn rate_limited_github_error_maps_to_cannot_ask() {
        assert!(matches!(
            classify_github_error::<()>(GitHubError::RateLimited { until: None }),
            ProposalAnswer::CannotAsk(_)
        ));
    }

    #[test]
    fn server_error_status_maps_to_cannot_ask() {
        assert!(matches!(
            classify_github_error::<()>(GitHubError::Status {
                method: "POST",
                path: "/pulls".into(),
                status: 503,
                message: "service unavailable".into(),
            }),
            ProposalAnswer::CannotAsk(_)
        ));
    }

    #[test]
    fn unreachable_app_auth_error_maps_to_cannot_ask() {
        assert!(matches!(
            classify_github_error::<()>(GitHubError::App(AppError::Unreachable)),
            ProposalAnswer::CannotAsk(_)
        ));
    }

    #[test]
    fn rate_limited_app_auth_error_maps_to_cannot_ask() {
        assert!(matches!(
            classify_github_error::<()>(GitHubError::App(AppError::RateLimited { until: None })),
            ProposalAnswer::CannotAsk(_)
        ));
    }

    #[test]
    fn client_status_error_maps_to_refused() {
        assert!(matches!(
            classify_github_error::<()>(GitHubError::Status {
                method: "POST",
                path: "/pulls".into(),
                status: 422,
                message: "validation failed".into(),
            }),
            ProposalAnswer::Refused(_)
        ));
    }

    #[test]
    fn unauthorized_github_error_maps_to_refused() {
        assert!(matches!(
            classify_github_error::<()>(GitHubError::Unauthorized { status: 403 }),
            ProposalAnswer::Refused(_)
        ));
    }

    #[test]
    fn not_found_github_error_maps_to_refused() {
        assert!(matches!(
            classify_github_error::<()>(GitHubError::NotFound {
                path: "/pulls".into(),
            }),
            ProposalAnswer::Refused(_)
        ));
    }

    #[test]
    fn app_setup_error_maps_to_refused() {
        assert!(matches!(
            classify_github_error::<()>(GitHubError::App(AppError::Setup("missing key".into()))),
            ProposalAnswer::Refused(_)
        ));
    }

    #[test]
    fn app_refused_error_maps_to_refused() {
        assert!(matches!(
            classify_github_error::<()>(GitHubError::App(AppError::Refused {
                operation: "token".into(),
                status: 403,
            })),
            ProposalAnswer::Refused(_)
        ));
    }
}
