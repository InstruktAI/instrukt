//! Work-owned GitHub adapter for outside contribution intake and adoption
//! (`project/instrukt/spec/feature/work/github-apps`, Outside contribution
//! readiness).
//!
//! Every operation runs under the project App with its own narrowly scoped
//! installation credential (`ContributionRead`, `ContributionCheck`,
//! `ContributionNotice`, `ContributionDisposition`). No personal credential,
//! author App, or reviewer App is ever used here.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Instant;

use instrukt_core::github::{AppError, Credential};
use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_core::interfaces::{ContributionReadiness as _, ContributionReadinessReport};
use instrukt_core::state_db::StateRead;
use instrukt_core::state_db::rusqlite::params;
use instrukt_runner::interfaces::{
    CheckRunPublishRequest, ContributionActorRole, ContributionComment, ContributionGitHub,
    ContributionIdentity, ContributionPortError, ObservedCheckRun, ObservedContributionPull,
    PublishedNotice, PullStateAction,
};
use jiff::Timestamp;
use serde_json::{Value, json};

use super::_apps::GitHubAccess;
use super::_github::{
    GitHub, GitHubError, MAX_PAGES, decode, link_admitted, log, meter_raw_response,
};
use super::_github_surfaces::{
    ConditionalList, encode_path_segment, encode_query_value, parse_next_link,
};

/// Work's implementation of [`ContributionGitHub`], backed by [`GitHubAccess`].
#[derive(Clone)]
pub struct WorkContributionGitHub {
    access: Arc<GitHubAccess>,
}

impl WorkContributionGitHub {
    pub fn new(access: Arc<GitHubAccess>) -> Self {
        Self { access }
    }
}

impl ContributionGitHub for WorkContributionGitHub {
    fn readiness(&self, repository: &str, now: Timestamp) -> ContributionReadinessReport {
        self.access.contribution_readiness(repository, now)
    }

    fn project_identity(&self) -> Result<ContributionIdentity, ContributionPortError> {
        let project_app_id = self.access.project_app_id().map_err(map_app_error)?;
        let project_bot = self.access.project_bot().map_err(map_app_error)?;
        let configured_bots = self.access.configured_bots().map_err(map_app_error)?;
        Ok(ContributionIdentity {
            project_app_id,
            project_bot,
            configured_bots,
        })
    }

    fn read_token(
        &self,
        repository: &str,
        now: Timestamp,
    ) -> Result<Arc<Credential>, ContributionPortError> {
        self.access
            .contribution_read_token(repository, now)
            .map_err(map_app_error)
    }

    fn todo_pulls(&self, project: &ProjectSlug) -> Result<BTreeSet<u64>, ContributionPortError> {
        let Some(db) = StateRead::open(self.access.home())
            .map_err(|err| ContributionPortError::Unavailable(err.to_string()))?
        else {
            return Ok(BTreeSet::new());
        };
        let mut stmt = db
            .conn()
            .prepare(
                "SELECT r.pull_number FROM reflections r JOIN todos t ON t.id = r.todo_id
                 WHERE t.project = ?1 AND r.pull_number IS NOT NULL",
            )
            .map_err(|err| ContributionPortError::Unavailable(err.to_string()))?;
        let rows = stmt
            .query_map([project.as_str()], |row| row.get::<_, u64>(0))
            .map_err(|err| ContributionPortError::Unavailable(err.to_string()))?;
        rows.collect::<Result<BTreeSet<_>, _>>()
            .map_err(|err| ContributionPortError::Unavailable(err.to_string()))
    }

    fn settled_pulls(
        &self,
        project: &ProjectSlug,
        repository: &str,
    ) -> Result<BTreeSet<u64>, ContributionPortError> {
        let Some(db) = StateRead::open(self.access.home())
            .map_err(|err| ContributionPortError::Unavailable(err.to_string()))?
        else {
            return Ok(BTreeSet::new());
        };
        let mut stmt = db
            .conn()
            .prepare(
                "SELECT pull_request FROM contribution_settlements
                 WHERE project = ?1 AND repository = ?2",
            )
            .map_err(|err| ContributionPortError::Unavailable(err.to_string()))?;
        let rows = stmt
            .query_map(params![project.as_str(), repository], |row| {
                row.get::<_, u64>(0)
            })
            .map_err(|err| ContributionPortError::Unavailable(err.to_string()))?;
        rows.collect::<Result<BTreeSet<_>, _>>()
            .map_err(|err| ContributionPortError::Unavailable(err.to_string()))
    }

    fn list_check_runs(
        &self,
        repository: &str,
        sha: &CommitSha,
        check_name: &str,
        clock: &dyn Fn() -> Timestamp,
    ) -> Result<Vec<ObservedCheckRun>, ContributionPortError> {
        let gh = self
            .access
            .contribution_read_client(repository, clock)
            .map_err(map_app_error)?;
        let raw_runs = list_check_runs(&gh, sha.as_str(), check_name).map_err(map_github_error)?;
        raw_runs
            .iter()
            .map(parse_check_run)
            .collect::<Result<Vec<_>, _>>()
    }

    fn publish_check_run(
        &self,
        repository: &str,
        request: &CheckRunPublishRequest,
        clock: &dyn Fn() -> Timestamp,
    ) -> Result<ObservedCheckRun, ContributionPortError> {
        let gh = self
            .access
            .contribution_check_client(repository, clock)
            .map_err(map_app_error)?;
        let mut output = json!({
            "title": request.title,
            "summary": request.summary,
        });
        if let Some(text) = &request.text {
            output["text"] = Value::String(text.clone());
        }
        let mut payload = json!({
            "name": request.name,
            "head_sha": request.head_sha.as_str(),
            "external_id": request.external_id,
            "status": request.status.as_str(),
            "output": output,
        });
        if let Some(conclusion) = request.conclusion {
            payload["conclusion"] = Value::String(conclusion.as_str().to_owned());
        }
        let value = match request.existing_id {
            Some(id) => gh
                .patch(&format!("/check-runs/{id}"), &payload)
                .map_err(map_github_error)?,
            None => gh.post("/check-runs", &payload).map_err(map_github_error)?,
        };
        parse_check_run(&value)
    }

    fn resolve_owners(
        &self,
        repository: &str,
        configured_approvers: &[String],
        clock: &dyn Fn() -> Timestamp,
    ) -> Result<Vec<String>, ContributionPortError> {
        let gh = self
            .access
            .contribution_read_client(repository, clock)
            .map_err(map_app_error)?;
        gh.resolve_project_owners(configured_approvers)
            .map_err(map_github_error)
    }

    fn fetch_pull(
        &self,
        repository: &str,
        pull_request: u64,
        clock: &dyn Fn() -> Timestamp,
    ) -> Result<ObservedContributionPull, ContributionPortError> {
        let gh = self
            .access
            .contribution_read_client(repository, clock)
            .map_err(map_app_error)?;
        let value = gh
            .read(&format!("/pulls/{pull_request}"))
            .map_err(map_github_error)?;
        parse_pull(repository, &value)
    }

    fn collaborator_role(
        &self,
        repository: &str,
        login: &str,
        clock: &dyn Fn() -> Timestamp,
    ) -> Result<ContributionActorRole, ContributionPortError> {
        let gh = self
            .access
            .contribution_read_client(repository, clock)
            .map_err(map_app_error)?;
        let role = gh.collaborator_role(login).map_err(map_github_error)?;
        Ok(ContributionActorRole {
            login: role.login,
            is_admin: role.permission.is_admin(),
            can_write: role.permission.can_write(),
            is_bot: role.is_bot,
        })
    }

    fn post_notice(
        &self,
        repository: &str,
        pull_request: u64,
        body: &str,
        clock: &dyn Fn() -> Timestamp,
    ) -> Result<PublishedNotice, ContributionPortError> {
        let gh = self
            .access
            .contribution_notice_client(repository, clock)
            .map_err(map_app_error)?;
        let value = gh
            .post(
                &format!("/issues/{pull_request}/comments"),
                &json!({ "body": body }),
            )
            .map_err(map_github_error)?;
        let comment_id = value["id"].as_u64().ok_or_else(|| {
            ContributionPortError::Incomplete("published notice comment missing id".to_owned())
        })?;
        let node_id = value["node_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                ContributionPortError::Incomplete(
                    "published notice comment missing node_id".to_owned(),
                )
            })?
            .to_owned();
        let html_url = value["html_url"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| value["url"].as_str())
            .ok_or_else(|| {
                ContributionPortError::Incomplete(
                    "published notice comment missing html_url".to_owned(),
                )
            })?
            .to_owned();
        let created_at = value["created_at"].as_str().unwrap_or_default().to_owned();
        Ok(PublishedNotice {
            comment_id,
            node_id,
            html_url,
            created_at,
        })
    }

    fn list_pr_comments(
        &self,
        repository: &str,
        pull_request: u64,
        clock: &dyn Fn() -> Timestamp,
    ) -> Result<Vec<ContributionComment>, ContributionPortError> {
        let gh = self
            .access
            .contribution_read_client(repository, clock)
            .map_err(map_app_error)?;
        let ConditionalList::Fresh {
            items, incomplete, ..
        } = gh
            .list_issue_comments_conditional(pull_request, None, None)
            .map_err(map_github_error)?
        else {
            return Err(ContributionPortError::Incomplete(
                "unexpected 304 Not Modified for unconditional PR comment listing".to_owned(),
            ));
        };
        if incomplete {
            return Err(ContributionPortError::Incomplete(format!(
                "pull request #{pull_request} comment listing was truncated at page limit"
            )));
        }
        items
            .iter()
            .map(parse_comment)
            .collect::<Result<Vec<_>, _>>()
    }

    fn set_pull_state(
        &self,
        repository: &str,
        pull_request: u64,
        action: PullStateAction,
        clock: &dyn Fn() -> Timestamp,
    ) -> Result<ObservedContributionPull, ContributionPortError> {
        let gh = self
            .access
            .contribution_disposition_client(repository, clock)
            .map_err(map_app_error)?;
        let value = gh
            .patch(
                &format!("/pulls/{pull_request}"),
                &json!({ "state": action.github_state() }),
            )
            .map_err(map_github_error)?;
        parse_pull(repository, &value)
    }
}

fn list_check_runs(gh: &GitHub, sha: &str, check_name: &str) -> Result<Vec<Value>, GitHubError> {
    let path = format!(
        "/commits/{}/check-runs?check_name={}&per_page=100",
        encode_path_segment(sha),
        encode_query_value(check_name)
    );
    let crab = gh.octocrab()?;
    let base_uri: http::Uri = gh
        .api()
        .parse()
        .map_err(|err: http::uri::InvalidUri| GitHubError::Unreachable(err.to_string()))?;
    let route = gh.repo_route(&path);
    let meter = gh.meter();
    let call_key = gh.call_key();
    let started = Instant::now();
    let (status, mut next_link, text) = gh.call("GET", &path, async move {
        let response = meter_raw_response(&meter, &call_key, crab._get(route).await)?;
        let status = response.status().as_u16();
        let next = parse_next_link(response.headers());
        let response = octocrab::map_github_error(response).await?;
        let text = crab.body_to_string(response).await?;
        Ok((status, next, text))
    })?;
    log(status, "GET", &path, started);
    let mut runs = decode_check_runs_page(&path, &text)?;
    let mut pages = 1usize;
    while let Some(next) = next_link.take() {
        if !link_admitted(&base_uri, &next) {
            return Err(GitHubError::Decode {
                path: path.clone(),
                message: "GitHub pagination link changed scheme or origin".to_owned(),
            });
        }
        if pages >= MAX_PAGES {
            return Err(GitHubError::Decode {
                path: path.clone(),
                message: format!("check-runs listing exceeded {MAX_PAGES} pages"),
            });
        }
        pages += 1;
        let crab = gh.octocrab()?;
        let next_route = next.to_string();
        let meter = gh.meter();
        let call_key = gh.call_key();
        let started = Instant::now();
        let (page_status, page_next, page_text) = gh.call("GET", &path, async move {
            let response = meter_raw_response(&meter, &call_key, crab._get(next_route).await)?;
            let status = response.status().as_u16();
            let next = parse_next_link(response.headers());
            let response = octocrab::map_github_error(response).await?;
            let text = crab.body_to_string(response).await?;
            Ok((status, next, text))
        })?;
        log(page_status, "GET", &path, started);
        runs.extend(decode_check_runs_page(&path, &page_text)?);
        next_link = page_next;
    }
    Ok(runs)
}

fn decode_check_runs_page(path: &str, text: &str) -> Result<Vec<Value>, GitHubError> {
    let body = decode(path, text)?;
    let Some(items) = body["check_runs"].as_array() else {
        return Err(GitHubError::Decode {
            path: path.to_owned(),
            message: "expected check_runs array in response".to_owned(),
        });
    };
    Ok(items.clone())
}

fn map_app_error(error: AppError) -> ContributionPortError {
    match error {
        AppError::Setup(message) => ContributionPortError::Unready(message),
        AppError::Unreachable | AppError::RateLimited { .. } => {
            ContributionPortError::Unavailable(error.to_string())
        }
        AppError::Refused { status, .. } if status >= 500 => {
            ContributionPortError::Unavailable(error.to_string())
        }
        AppError::Refused { .. } => ContributionPortError::Unready(error.to_string()),
    }
}

fn map_github_error(error: GitHubError) -> ContributionPortError {
    match error {
        GitHubError::App(app) => map_app_error(app),
        GitHubError::OperationApp(op) => map_app_error(op.into()),
        GitHubError::RateLimited { .. } | GitHubError::Unreachable(_) => {
            ContributionPortError::Unavailable(error.to_string())
        }
        GitHubError::Status { status, .. } if status >= 500 => {
            ContributionPortError::Unavailable(error.to_string())
        }
        GitHubError::Decode { .. } | GitHubError::IncompleteOrDeletedEditor { .. } => {
            ContributionPortError::Incomplete(error.to_string())
        }
        GitHubError::Unauthorized { .. } => ContributionPortError::Unready(error.to_string()),
        other => ContributionPortError::Refused(other.to_string()),
    }
}

fn parse_check_run(value: &Value) -> Result<ObservedCheckRun, ContributionPortError> {
    let id = value["id"].as_u64().ok_or_else(|| {
        ContributionPortError::Incomplete("check run missing numeric id".to_owned())
    })?;
    let name = value["name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ContributionPortError::Incomplete("check run missing name".to_owned()))?
        .to_owned();
    let head_sha = value["head_sha"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ContributionPortError::Incomplete("check run missing head_sha".to_owned()))?
        .to_owned();
    let status = value["status"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ContributionPortError::Incomplete("check run missing status".to_owned()))?
        .to_owned();
    let conclusion = value["conclusion"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let external_id = value["external_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let app_id = value["app"]["id"].as_u64();
    let app_slug = value["app"]["slug"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let output_title = value["output"]["title"].as_str().map(str::to_owned);
    let output_summary = value["output"]["summary"].as_str().map(str::to_owned);
    Ok(ObservedCheckRun {
        id,
        name,
        head_sha,
        external_id,
        status,
        conclusion,
        app_id,
        app_slug,
        output_title,
        output_summary,
    })
}

fn parse_pull(
    base_repository: &str,
    value: &Value,
) -> Result<ObservedContributionPull, ContributionPortError> {
    let number = value["number"].as_u64().ok_or_else(|| {
        ContributionPortError::Incomplete("pull request missing number".to_owned())
    })?;
    let state = value["state"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ContributionPortError::Incomplete("pull request missing state".to_owned()))?
        .to_owned();
    let draft = value["draft"].as_bool().unwrap_or(false);
    let merged = value["merged"].as_bool().unwrap_or(false);
    let title = value["title"].as_str().unwrap_or_default().to_owned();
    let body = value["body"].as_str().unwrap_or_default().to_owned();
    let html_url = value["html_url"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| value["url"].as_str())
        .unwrap_or_default()
        .to_owned();
    let head_sha = value["head"]["sha"]
        .as_str()
        .and_then(|s| CommitSha::parse(s).ok());
    let head_ref = value["head"]["ref"].as_str().unwrap_or_default().to_owned();
    let head_repo_full_name = value["head"]["repo"]["full_name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let head_is_fork = match &head_repo_full_name {
        Some(head_repo) => !head_repo.eq_ignore_ascii_case(base_repository),
        // A deleted fork leaves `head.repo` null on GitHub; treat as fork.
        None => true,
    };
    let base_ref = value["base"]["ref"].as_str().unwrap_or_default().to_owned();
    let base_sha = value["base"]["sha"]
        .as_str()
        .and_then(|s| CommitSha::parse(s).ok());
    let author_login = value["user"]["login"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let author_id = value["user"]["id"].as_u64();
    let author_node_id = value["user"]["node_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let author_is_bot = value["user"]["type"]
        .as_str()
        .is_some_and(|t| t.eq_ignore_ascii_case("Bot"))
        || author_login
            .as_deref()
            .is_some_and(|login| login.to_ascii_lowercase().ends_with("[bot]"));
    let author_association = value["author_association"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let updated_at = value["updated_at"].as_str().unwrap_or_default().to_owned();
    Ok(ObservedContributionPull {
        number,
        state,
        draft,
        merged,
        title,
        body,
        html_url,
        head_sha,
        head_ref,
        head_repo_full_name,
        head_is_fork,
        base_ref,
        base_sha,
        author_login,
        author_id,
        author_node_id,
        author_is_bot,
        author_association,
        updated_at,
    })
}

fn parse_comment(value: &Value) -> Result<ContributionComment, ContributionPortError> {
    let id = value["id"]
        .as_u64()
        .ok_or_else(|| ContributionPortError::Incomplete("comment missing id".to_owned()))?;
    let node_id = value["node_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ContributionPortError::Incomplete("comment missing node_id".to_owned()))?
        .to_owned();
    let html_url = value["html_url"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| value["url"].as_str())
        .unwrap_or_default()
        .to_owned();
    let body = value["body"].as_str().unwrap_or_default().to_owned();
    let author_login = value["user"]["login"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ContributionPortError::Incomplete("comment missing user.login".to_owned()))?
        .to_owned();
    let author_id = value["user"]["id"].as_u64();
    let author_node_id = value["user"]["node_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let author_is_bot = value["user"]["type"]
        .as_str()
        .is_some_and(|t| t.eq_ignore_ascii_case("Bot"))
        || author_login.to_ascii_lowercase().ends_with("[bot]");
    let created_at = value["created_at"].as_str().unwrap_or_default().to_owned();
    let updated_at = value["updated_at"]
        .as_str()
        .unwrap_or(&created_at)
        .to_owned();
    Ok(ContributionComment {
        id,
        node_id,
        html_url,
        body,
        author_login,
        author_id,
        author_node_id,
        author_is_bot,
        created_at,
        updated_at,
    })
}
