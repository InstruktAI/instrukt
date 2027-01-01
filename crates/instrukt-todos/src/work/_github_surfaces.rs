//! Per-surface GitHub REST & GraphQL primitives and shared surface observer
//! for mention observation, pull-request co-review observation, writer/edit-history
//! verification, thread context assembly, and native inline review replies.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;
use std::time::Instant;

use instrukt_runner::events::CoreviewSurface;
use instrukt_runner::validators::CachedValidator;
use serde_json::{Value, json};

use super::_github::{
    GitHub, GitHubError, MAX_PAGES, decode, extract_etag, if_none_match_header, link_admitted, log,
};

/// Canonical cross-surface identifier for a GitHub comment or review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CommentKey {
    IssueComment(u64),
    PrReview(u64),
    PrReviewComment(u64),
}

impl CommentKey {
    pub fn parse(raw: &str) -> Option<Self> {
        let (prefix, rest) = raw.split_once(':')?;
        if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let id = rest.parse::<u64>().ok()?;
        match prefix {
            "issue-comment" => Some(Self::IssueComment(id)),
            "pr-review" => Some(Self::PrReview(id)),
            "pr-review-comment" => Some(Self::PrReviewComment(id)),
            _ => None,
        }
    }

    pub fn id(self) -> u64 {
        match self {
            Self::IssueComment(id) | Self::PrReview(id) | Self::PrReviewComment(id) => id,
        }
    }
}

impl fmt::Display for CommentKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IssueComment(id) => write!(f, "issue-comment:{id}"),
            Self::PrReview(id) => write!(f, "pr-review:{id}"),
            Self::PrReviewComment(id) => write!(f, "pr-review-comment:{id}"),
        }
    }
}

/// Repository collaborator permission reported by GitHub's
/// `/collaborators/{login}/permission` endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepoPermission {
    Admin,
    Write,
    Read,
    None,
}

impl RepoPermission {
    pub fn can_write(self) -> bool {
        matches!(self, Self::Admin | Self::Write)
    }

    pub fn is_admin(self) -> bool {
        matches!(self, Self::Admin)
    }
}

/// Collaborator permission and account kind for a single GitHub login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollaboratorRole {
    pub login: String,
    pub permission: RepoPermission,
    pub is_bot: bool,
}

/// Whether `role` for `login` holds project-owner standing: a non-bot
/// repository admin, or a non-bot collaborator with write access listed in
/// `github.approvers` (`github-record`, `approvals`).
pub(crate) fn is_project_owner(
    role: &CollaboratorRole,
    login: &str,
    configured_approvers: &[String],
) -> bool {
    !role.is_bot
        && (role.permission.is_admin()
            || (role.permission.can_write()
                && configured_approvers
                    .iter()
                    .any(|approver| approver.eq_ignore_ascii_case(login))))
}

/// One writer (original author or editor) recorded in GitHub's edit history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentWriter {
    pub login: String,
    pub is_bot: bool,
}

/// Result of a conditional paginated list request on a comment or review
/// surface.
#[derive(Debug, Clone, PartialEq)]
pub enum ConditionalList {
    NotModified,
    Fresh {
        items: Vec<Value>,
        etag: Option<String>,
        multi_page: bool,
        incomplete: bool,
    },
}

/// Logical conversation thread whose prior comments are assembled on demand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadRef {
    Issue(u64),
    PullConversation(u64),
    PullReviewThread {
        pr_number: u64,
        top_level_comment_id: u64,
    },
}

/// Live-verified comment or review fetched by [`CommentKey`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchedComment {
    pub key: CommentKey,
    pub target_number: u64,
    pub thread_key: String,
    pub node_id: String,
    pub html_url: String,
    pub body: String,
    pub author_login: String,
    pub author_is_bot: bool,
    pub created_at: String,
    pub updated_at: String,
    pub top_level_comment_id: Option<u64>,
    pub diff_path: Option<String>,
    pub diff_line: Option<u64>,
    pub review_state: Option<String>,
    pub in_reply_to_id: Option<u64>,
    pub pull_request_review_id: Option<u64>,
}

const WRITERS_QUERY: &str = r#"
query($id: ID!, $cursor: String) {
  node(id: $id) {
    ... on IssueComment {
      author { __typename login }
      userContentEdits(first: 100, after: $cursor) {
        pageInfo { hasNextPage endCursor }
        nodes { editor { __typename login } }
      }
    }
    ... on PullRequestReview {
      author { __typename login }
      userContentEdits(first: 100, after: $cursor) {
        pageInfo { hasNextPage endCursor }
        nodes { editor { __typename login } }
      }
    }
    ... on PullRequestReviewComment {
      author { __typename login }
      userContentEdits(first: 100, after: $cursor) {
        pageInfo { hasNextPage endCursor }
        nodes { editor { __typename login } }
      }
    }
  }
}
"#;

const PR_REVIEWS_UPDATED_AT_QUERY: &str = r#"
query($ids: [ID!]!) {
  nodes(ids: $ids) {
    ... on PullRequestReview {
      id
      updatedAt
    }
  }
}
"#;

const PR_REVIEW_NODES_CHUNK: usize = 100;

impl GitHub {
    /// Batched GraphQL lookup of `PullRequestReview.updatedAt` for every
    /// review node ID returned by `GET /pulls/{n}/reviews` (`SC-8`, `F-3`).
    /// Chunks at 100 IDs per request and fails closed if GraphQL fails or
    /// omits any requested review node or `updatedAt` timestamp.
    pub fn fetch_pr_review_updated_at(
        &self,
        node_ids: &[String],
    ) -> Result<BTreeMap<String, String>, GitHubError> {
        let mut out = BTreeMap::new();
        for chunk in node_ids.chunks(PR_REVIEW_NODES_CHUNK) {
            let data = self.graphql(PR_REVIEWS_UPDATED_AT_QUERY, &json!({ "ids": chunk }))?;
            let Some(nodes) = data["nodes"].as_array() else {
                return Err(GitHubError::Decode {
                    path: "/graphql".to_owned(),
                    message: "PullRequestReview nodes response missing array".to_owned(),
                });
            };
            for node in nodes {
                if let (Some(id), Some(updated_at)) = (
                    node["id"].as_str().filter(|s| !s.is_empty()),
                    node["updatedAt"].as_str().filter(|s| !s.is_empty()),
                ) {
                    out.insert(id.to_owned(), updated_at.to_owned());
                }
            }
            for requested in chunk {
                if !out.contains_key(requested) {
                    return Err(GitHubError::Decode {
                        path: "/graphql".to_owned(),
                        message: format!(
                            "PullRequestReview GraphQL nodes omitted updatedAt for `{requested}`"
                        ),
                    });
                }
            }
        }
        Ok(out)
    }

    /// Conditional paginated listing of issue or PR conversation comments.
    pub fn list_issue_comments_conditional(
        &self,
        issue_or_pr_number: u64,
        etag: Option<&str>,
        since: Option<&str>,
    ) -> Result<ConditionalList, GitHubError> {
        let mut path = format!("/issues/{issue_or_pr_number}/comments?per_page=100");
        if let Some(since) = since {
            path.push_str("&since=");
            path.push_str(&encode_query_value(since));
        }
        self.list_conditional(&path, etag)
    }

    /// Conditional paginated listing of pull-request native reviews. Never
    /// caches page-1 `ETag` when `Link: rel="next"` is present so edits on
    /// later pages are never hidden behind a page-1 `304`.
    pub fn list_pr_reviews_conditional(
        &self,
        pr_number: u64,
        etag: Option<&str>,
    ) -> Result<ConditionalList, GitHubError> {
        let path = format!("/pulls/{pr_number}/reviews?per_page=100");
        self.list_conditional(&path, etag)
    }

    /// Conditional paginated listing of pull-request inline review comments.
    pub fn list_pr_review_comments_conditional(
        &self,
        pr_number: u64,
        etag: Option<&str>,
        since: Option<&str>,
    ) -> Result<ConditionalList, GitHubError> {
        let mut path = format!("/pulls/{pr_number}/comments?per_page=100");
        if let Some(since) = since {
            path.push_str("&since=");
            path.push_str(&encode_query_value(since));
        }
        self.list_conditional(&path, etag)
    }

    /// Repository collaborator permission and bot status for `login`.
    pub fn collaborator_role(&self, login: &str) -> Result<CollaboratorRole, GitHubError> {
        let path = format!("/collaborators/{}/permission", encode_path_segment(login));
        let answer = match self.read(&path) {
            Ok(value) => value,
            Err(GitHubError::NotFound { .. }) => {
                return Ok(CollaboratorRole {
                    login: login.to_owned(),
                    permission: RepoPermission::None,
                    is_bot: is_bot_login(login),
                });
            }
            Err(err) => return Err(err),
        };
        parse_collaborator_role(login, &path, &answer)
    }

    /// Complete writer list (original author + every editor from paginated
    /// GraphQL `userContentEdits`). Fails closed on null/deleted (`Ghost`)
    /// authors or editors, missing node, or incomplete pagination.
    pub fn fetch_comment_writers(&self, node_id: &str) -> Result<Vec<CommentWriter>, GitHubError> {
        let mut writers: Vec<CommentWriter> = Vec::new();
        let mut by_lower: BTreeMap<String, usize> = BTreeMap::new();
        let mut cursor: Option<String> = None;
        let mut pages = 0usize;

        loop {
            if pages >= MAX_PAGES {
                return Err(GitHubError::IncompleteOrDeletedEditor {
                    node_id: node_id.to_owned(),
                    detail: format!("userContentEdits pagination exceeded {MAX_PAGES} pages"),
                });
            }
            pages += 1;
            let vars = json!({
                "id": node_id,
                "cursor": cursor,
            });
            let data = self.graphql(WRITERS_QUERY, &vars)?;
            let node = &data["node"];
            if !node.is_object() {
                return Err(GitHubError::IncompleteOrDeletedEditor {
                    node_id: node_id.to_owned(),
                    detail: "GraphQL node is missing or null".to_owned(),
                });
            }
            if pages == 1 {
                let author = parse_graphql_actor(node_id, "author", &node["author"])?;
                record_writer(&mut writers, &mut by_lower, author);
            }
            let edits = &node["userContentEdits"];
            let Some(nodes) = edits["nodes"].as_array() else {
                return Err(GitHubError::IncompleteOrDeletedEditor {
                    node_id: node_id.to_owned(),
                    detail: "userContentEdits.nodes missing or not an array".to_owned(),
                });
            };
            for entry in nodes {
                let editor = parse_graphql_actor(node_id, "editor", &entry["editor"])?;
                record_writer(&mut writers, &mut by_lower, editor);
            }
            let has_next = edits["pageInfo"]["hasNextPage"].as_bool().ok_or_else(|| {
                GitHubError::IncompleteOrDeletedEditor {
                    node_id: node_id.to_owned(),
                    detail: "userContentEdits.pageInfo.hasNextPage missing".to_owned(),
                }
            })?;
            if !has_next {
                break;
            }
            let next_cursor = edits["pageInfo"]["endCursor"]
                .as_str()
                .filter(|c| !c.is_empty())
                .ok_or_else(|| GitHubError::IncompleteOrDeletedEditor {
                    node_id: node_id.to_owned(),
                    detail: "userContentEdits.pageInfo.endCursor missing while hasNextPage is true"
                        .to_owned(),
                })?;
            cursor = Some(next_cursor.to_owned());
        }
        Ok(writers)
    }

    /// On-demand full chronological listing of comments (and native PR review
    /// bodies for [`ThreadRef::PullConversation`]) in a single conversation or
    /// inline review thread for bounded context assembly.
    pub fn fetch_thread_comments(
        &self,
        thread: &ThreadRef,
    ) -> Result<Vec<(CommentKey, Value)>, GitHubError> {
        match thread {
            ThreadRef::Issue(n) => {
                let items = self.list(&format!("/issues/{n}/comments"))?;
                Ok(items
                    .into_iter()
                    .filter_map(|v| Some((CommentKey::IssueComment(v["id"].as_u64()?), v)))
                    .collect())
            }
            ThreadRef::PullConversation(pr) => {
                let comments = self.list(&format!("/issues/{pr}/comments"))?;
                let reviews = self.list(&format!("/pulls/{pr}/reviews"))?;
                let mut combined: Vec<(CommentKey, Value)> =
                    Vec::with_capacity(comments.len() + reviews.len());
                for v in comments {
                    if let Some(id) = v["id"].as_u64() {
                        combined.push((CommentKey::IssueComment(id), v));
                    }
                }
                for v in reviews {
                    if let Some(id) = v["id"].as_u64() {
                        combined.push((CommentKey::PrReview(id), v));
                    }
                }
                combined.sort_by(|(ka, va), (kb, vb)| {
                    compare_entry_timestamps(entry_timestamp(va), entry_timestamp(vb))
                        .then_with(|| ka.cmp(kb))
                });
                Ok(combined)
            }
            ThreadRef::PullReviewThread {
                pr_number,
                top_level_comment_id,
            } => {
                let all = self.list(&format!("/pulls/{pr_number}/comments"))?;
                Ok(all
                    .into_iter()
                    .filter(|c| {
                        c["id"].as_u64() == Some(*top_level_comment_id)
                            || c["in_reply_to_id"].as_u64() == Some(*top_level_comment_id)
                    })
                    .filter_map(|v| Some((CommentKey::PrReviewComment(v["id"].as_u64()?), v)))
                    .collect())
            }
        }
    }

    /// Live-fetches a single comment or review by [`CommentKey`] and verifies
    /// that it belongs to `expected_issue` or `expected_pr`.
    pub fn fetch_comment_by_key(
        &self,
        key: CommentKey,
        expected_issue: Option<u64>,
        expected_pr: Option<u64>,
    ) -> Result<FetchedComment, GitHubError> {
        match key {
            CommentKey::IssueComment(id) => {
                let path = format!("/issues/comments/{id}");
                let value = self.read(&path)?;
                let target_number = value["issue_url"]
                    .as_str()
                    .and_then(trailing_number)
                    .ok_or_else(|| GitHubError::Decode {
                        path: path.clone(),
                        message: "issue comment missing valid issue_url".to_owned(),
                    })?;
                let belongs =
                    Some(target_number) == expected_issue || Some(target_number) == expected_pr;
                if !belongs {
                    return Err(GitHubError::Invalid {
                        method: "GET",
                        path,
                        status: 422,
                        detail: format!(
                            "comment `{key}` belongs to #{target_number}, not this todo's reflected issue or pull request"
                        ),
                    });
                }
                let thread_key = if Some(target_number) == expected_pr {
                    format!("pr:{target_number}")
                } else {
                    format!("issue:{target_number}")
                };
                decode_fetched_comment(key, target_number, thread_key, None, &path, &value)
            }
            CommentKey::PrReview(id) => {
                let Some(pr) = expected_pr else {
                    return Err(GitHubError::NotFound {
                        path: format!("/pulls/reviews/{id}"),
                    });
                };
                let path = format!("/pulls/{pr}/reviews/{id}");
                let value = self.read(&path)?;
                if let Some(url) = value["pull_request_url"].as_str()
                    && trailing_number(url) != Some(pr)
                {
                    return Err(GitHubError::Invalid {
                        method: "GET",
                        path,
                        status: 422,
                        detail: format!("review `{key}` does not belong to pull request #{pr}"),
                    });
                }
                decode_fetched_comment(key, pr, format!("pr:{pr}"), None, &path, &value)
            }
            CommentKey::PrReviewComment(id) => {
                let Some(pr) = expected_pr else {
                    return Err(GitHubError::NotFound {
                        path: format!("/pulls/comments/{id}"),
                    });
                };
                let path = format!("/pulls/comments/{id}");
                let value = self.read(&path)?;
                let target_pr = value["pull_request_url"]
                    .as_str()
                    .and_then(trailing_number)
                    .ok_or_else(|| GitHubError::Decode {
                        path: path.clone(),
                        message: "pull-request review comment missing valid pull_request_url"
                            .to_owned(),
                    })?;
                if target_pr != pr {
                    return Err(GitHubError::Invalid {
                        method: "GET",
                        path,
                        status: 422,
                        detail: format!(
                            "review comment `{key}` belongs to PR #{target_pr}, not this todo's PR #{pr}"
                        ),
                    });
                }
                let top_level = value["in_reply_to_id"].as_u64().unwrap_or(id);
                decode_fetched_comment(
                    key,
                    pr,
                    format!("pr-thread:{pr}:{top_level}"),
                    Some(top_level),
                    &path,
                    &value,
                )
            }
        }
    }

    /// Posts an inline reply to a pull-request review thread rooted at
    /// `top_level_comment_id`.
    pub fn post_pr_review_comment_reply(
        &self,
        pr_number: u64,
        top_level_comment_id: u64,
        body: &str,
    ) -> Result<Value, GitHubError> {
        self.post(
            &format!("/pulls/{pr_number}/comments/{top_level_comment_id}/replies"),
            &json!({ "body": body }),
        )
    }

    fn list_conditional(
        &self,
        path: &str,
        etag: Option<&str>,
    ) -> Result<ConditionalList, GitHubError> {
        let crab = self.octocrab()?;
        let base_uri: http::Uri = self
            .api()
            .parse()
            .map_err(|err: http::uri::InvalidUri| GitHubError::Unreachable(err.to_string()))?;
        let route = self.repo_route(path);
        let headers = etag.and_then(if_none_match_header);
        let meter = self.meter();
        let call_key = self.call_key();
        let started = Instant::now();
        let first = self.call("GET", path, async move {
            let response = super::_github::meter_raw_response(
                &meter,
                &call_key,
                crab._get_with_headers(route, headers).await,
            )?;
            let status = response.status().as_u16();
            if status == 304 {
                return Ok((status, None, None, None));
            }
            let etag = extract_etag(&response);
            let next = parse_next_link(response.headers());
            let response = octocrab::map_github_error(response).await?;
            let text = crab.body_to_string(response).await?;
            Ok((status, etag, next, Some(text)))
        })?;
        let (status, page1_etag, mut next_link, text) = first;
        log(status, "GET", path, started);
        let Some(text) = text else {
            return Ok(ConditionalList::NotModified);
        };
        let mut items = decode_array(path, &text)?;
        let multi_page = next_link.is_some();
        let mut pages = 1usize;
        let mut incomplete = false;
        while let Some(next) = next_link.take() {
            if !link_admitted(&base_uri, &next) {
                return Err(GitHubError::Decode {
                    path: path.to_owned(),
                    message: "GitHub pagination link changed scheme or origin".to_owned(),
                });
            }
            if pages >= MAX_PAGES {
                incomplete = true;
                break;
            }
            pages += 1;
            let crab = self.octocrab()?;
            let next_route = next.to_string();
            let meter = self.meter();
            let call_key = self.call_key();
            let started = Instant::now();
            let (page_status, page_next, page_text) = self.call("GET", path, async move {
                let response = super::_github::meter_raw_response(
                    &meter,
                    &call_key,
                    crab._get(next_route).await,
                )?;
                let status = response.status().as_u16();
                let next = parse_next_link(response.headers());
                let response = octocrab::map_github_error(response).await?;
                let text = crab.body_to_string(response).await?;
                Ok((status, next, text))
            })?;
            log(page_status, "GET", path, started);
            items.extend(decode_array(path, &page_text)?);
            next_link = page_next;
        }
        Ok(ConditionalList::Fresh {
            items,
            etag: if multi_page || incomplete {
                None
            } else {
                page1_etag
            },
            multi_page,
            incomplete,
        })
    }
}

fn decode_fetched_comment(
    key: CommentKey,
    target_number: u64,
    thread_key: String,
    top_level_comment_id: Option<u64>,
    path: &str,
    value: &Value,
) -> Result<FetchedComment, GitHubError> {
    let node_id = value["node_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| GitHubError::Decode {
            path: path.to_owned(),
            message: "comment missing node_id".to_owned(),
        })?
        .to_owned();
    let html_url = value["html_url"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| value["url"].as_str())
        .ok_or_else(|| GitHubError::Decode {
            path: path.to_owned(),
            message: "comment missing html_url".to_owned(),
        })?
        .to_owned();
    let body = value["body"].as_str().unwrap_or_default().to_owned();
    let author_login = value["user"]["login"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| GitHubError::Decode {
            path: path.to_owned(),
            message: "comment missing user.login".to_owned(),
        })?
        .to_owned();
    let author_is_bot = value["user"]["type"]
        .as_str()
        .is_some_and(|t| t.eq_ignore_ascii_case("Bot"))
        || is_bot_login(&author_login);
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
    let diff_path = value["path"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let diff_line = value["line"]
        .as_u64()
        .or_else(|| value["original_line"].as_u64());
    let review_state = value["state"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let in_reply_to_id = value["in_reply_to_id"].as_u64();
    let pull_request_review_id = value["pull_request_review_id"].as_u64();
    Ok(FetchedComment {
        key,
        target_number,
        thread_key,
        node_id,
        html_url,
        body,
        author_login,
        author_is_bot,
        created_at,
        updated_at,
        top_level_comment_id,
        diff_path,
        diff_line,
        review_state,
        in_reply_to_id,
        pull_request_review_id,
    })
}

fn parse_collaborator_role(
    login: &str,
    path: &str,
    answer: &Value,
) -> Result<CollaboratorRole, GitHubError> {
    let user = &answer["user"];
    let perms = &user["permissions"];
    let permission = if perms["admin"].as_bool() == Some(true)
        || answer["permission"].as_str() == Some("admin")
    {
        RepoPermission::Admin
    } else if perms["push"].as_bool() == Some(true)
        || perms["maintain"].as_bool() == Some(true)
        || matches!(answer["permission"].as_str(), Some("write" | "maintain"))
    {
        RepoPermission::Write
    } else if perms["pull"].as_bool() == Some(true)
        || matches!(
            answer["permission"].as_str(),
            Some("read" | "triage" | "pull")
        )
    {
        RepoPermission::Read
    } else if answer["permission"].as_str() == Some("none") {
        RepoPermission::None
    } else {
        return Err(GitHubError::Decode {
            path: path.to_owned(),
            message: "missing or unrecognized repository permission".to_owned(),
        });
    };
    let is_bot = user["type"]
        .as_str()
        .is_some_and(|t| t.eq_ignore_ascii_case("Bot"))
        || is_bot_login(login);
    Ok(CollaboratorRole {
        login: login.to_owned(),
        permission,
        is_bot,
    })
}

fn parse_graphql_actor(
    node_id: &str,
    field: &str,
    actor: &Value,
) -> Result<CommentWriter, GitHubError> {
    if actor.is_null() || !actor.is_object() {
        return Err(GitHubError::IncompleteOrDeletedEditor {
            node_id: node_id.to_owned(),
            detail: format!("GraphQL {field} is null or deleted"),
        });
    }
    let Some(login) = actor["login"].as_str().filter(|s| !s.is_empty()) else {
        return Err(GitHubError::IncompleteOrDeletedEditor {
            node_id: node_id.to_owned(),
            detail: format!("GraphQL {field}.login is missing"),
        });
    };
    if login.eq_ignore_ascii_case("ghost") {
        return Err(GitHubError::IncompleteOrDeletedEditor {
            node_id: node_id.to_owned(),
            detail: format!("GraphQL {field} is deleted account `{login}`"),
        });
    }
    let is_bot = actor["__typename"]
        .as_str()
        .is_some_and(|t| t.eq_ignore_ascii_case("Bot"))
        || is_bot_login(login);
    let canonical_login = if is_bot && !is_bot_login(login) {
        format!("{login}[bot]")
    } else {
        login.to_owned()
    };
    Ok(CommentWriter {
        login: canonical_login,
        is_bot,
    })
}

fn record_writer(
    writers: &mut Vec<CommentWriter>,
    by_lower: &mut BTreeMap<String, usize>,
    writer: CommentWriter,
) {
    let key = writer.login.to_ascii_lowercase();
    if let Some(&idx) = by_lower.get(&key) {
        writers[idx].is_bot |= writer.is_bot;
    } else {
        let idx = writers.len();
        by_lower.insert(key, idx);
        writers.push(writer);
    }
}

fn is_bot_login(login: &str) -> bool {
    login.to_ascii_lowercase().ends_with("[bot]")
}

pub(super) fn decode_array(path: &str, text: &str) -> Result<Vec<Value>, GitHubError> {
    match decode(path, text)? {
        Value::Array(items) => Ok(items),
        _ => Err(GitHubError::Decode {
            path: path.to_owned(),
            message: "expected a JSON array".to_owned(),
        }),
    }
}

pub(super) fn parse_next_link(headers: &http::HeaderMap) -> Option<http::Uri> {
    for value in headers.get_all(http::header::LINK) {
        let Ok(raw) = value.to_str() else {
            continue;
        };
        for part in raw.split(',') {
            let mut segments = part.split(';');
            let url_part = segments.next()?.trim();
            let is_next = segments.any(|param| {
                let param = param.trim();
                param.eq_ignore_ascii_case("rel=\"next\"") || param.eq_ignore_ascii_case("rel=next")
            });
            if is_next
                && let Some(inner) = url_part.strip_prefix('<').and_then(|s| s.strip_suffix('>'))
                && let Ok(uri) = inner.parse::<http::Uri>()
            {
                return Some(uri);
            }
        }
    }
    None
}

fn trailing_number(url: &str) -> Option<u64> {
    url.trim_end_matches('/').rsplit('/').next()?.parse().ok()
}

pub(crate) fn entry_timestamp(entry: &Value) -> &str {
    entry["created_at"]
        .as_str()
        .or_else(|| entry["submitted_at"].as_str())
        .unwrap_or_default()
}

pub(crate) fn compare_entry_timestamps(a: &str, b: &str) -> std::cmp::Ordering {
    match (a.parse::<jiff::Timestamp>(), b.parse::<jiff::Timestamp>()) {
        (Ok(ta), Ok(tb)) => ta.cmp(&tb),
        _ => a.cmp(b),
    }
}

/// Strict total ordering between `(a_at, a_key)` and `(b_at, b_key)`:
/// chronological RFC 3339 instant first, then numeric [`CommentKey`] ID.
pub(crate) fn compare_cursor_tuple(a_at: &str, a_key: &str, b_at: &str, b_key: &str) -> Ordering {
    compare_entry_timestamps(a_at, b_at).then_with(|| {
        match (CommentKey::parse(a_key), CommentKey::parse(b_key)) {
            (Some(ak), Some(bk)) => ak.cmp(&bk),
            _ => a_key.cmp(b_key),
        }
    })
}

/// Later of two RFC 3339 timestamps (falling back to lexicographic order).
pub(crate) fn max_timestamp(a: &str, b: &str) -> String {
    if compare_entry_timestamps(a, b) == Ordering::Less {
        b.to_owned()
    } else {
        a.to_owned()
    }
}

/// Whether a surface's latest observed timestamp moved strictly past the
/// `since` watermark that was sent on the conditional list request.
pub(crate) fn cursor_at_changed(fetched_since: &Option<String>, new_at: Option<&str>) -> bool {
    match (fetched_since.as_deref(), new_at) {
        (_, None) => false,
        (None, Some(_)) => true,
        (Some(old), Some(new)) => compare_entry_timestamps(new, old) == Ordering::Greater,
    }
}

/// Comment or review surface polled by either GitHub-mention or PR co-review
/// observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum ObservedSurface {
    IssueComments,
    PrIssueComments,
    PrReviews,
    PrReviewComments,
}

impl ObservedSurface {
    pub(crate) fn from_coreview(surface: CoreviewSurface) -> Self {
        match surface {
            CoreviewSurface::PrIssueComments => Self::PrIssueComments,
            CoreviewSurface::PrReviews => Self::PrReviews,
            CoreviewSurface::PrReviewComments => Self::PrReviewComments,
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::IssueComments => "issue_comments",
            Self::PrIssueComments => "pr_issue_comments",
            Self::PrReviews => "pr_reviews",
            Self::PrReviewComments => "pr_review_comments",
        }
    }

    pub(crate) fn supports_since(self) -> bool {
        !matches!(self, Self::PrReviews)
    }
}

/// Typed item decoded from a GitHub comment or review surface, carrying the
/// union of mention thread coordinates and pull-request co-review metadata.
pub(crate) struct ObservedSurfaceItem {
    pub(crate) key: CommentKey,
    pub(crate) target_label: String,
    pub(crate) thread_key: String,
    pub(crate) thread_ref: ThreadRef,
    pub(crate) top_level_comment_id: Option<u64>,
    pub(crate) in_reply_to_id: Option<u64>,
    pub(crate) pull_request_review_id: Option<u64>,
    pub(crate) diff_path: Option<String>,
    pub(crate) diff_line: Option<u64>,
    pub(crate) review_state: Option<String>,
    pub(crate) review_commit_id: Option<String>,
    pub(crate) node_id: String,
    pub(crate) html_url: String,
    pub(crate) body: String,
    pub(crate) author_login: String,
    pub(crate) created_at: String,
    pub(crate) effective_at: String,
}

/// Fresh conditional fetch result for one GitHub comment/review surface, with
/// `PullRequestReview.updatedAt` already resolved via batched GraphQL before
/// sorting or cursor comparison.
pub(crate) struct SurfaceFetch {
    pub(crate) items: Vec<ObservedSurfaceItem>,
    pub(crate) raw_json: Vec<Value>,
    /// What to keep once every item of this read is settled.
    pub(crate) validator: Option<CachedValidator>,
    pub(crate) multi_page: bool,
    pub(crate) incomplete: bool,
}

/// What a conditional read of a surface found.
pub(crate) enum SurfaceRead {
    /// GitHub holds what it held when the validator was kept. `renewed` is the
    /// validator to keep from now on, when GitHub answered with another.
    Unchanged {
        renewed: Option<CachedValidator>,
    },
    Changed(SurfaceFetch),
}

/// The validator to keep for an answer: its `ETag`, and a digest of the
/// answer. GitHub's `ETag` covers the credential as well, so a renewed
/// installation token is answered in full though nothing changed. The digest
/// is how such an answer is recognised as the one already settled.
pub(crate) fn validator_of(etag: String, answer: &impl serde::Serialize) -> CachedValidator {
    let digest = serde_json::to_string(answer)
        .map(|text| super::_model::digest_of(&text).as_str().to_owned())
        .unwrap_or_default();
    CachedValidator { etag, body: digest }
}

/// Whether `found` validates the same answer as `kept`.
pub(crate) fn same_answer(kept: Option<&CachedValidator>, found: &CachedValidator) -> bool {
    !found.body.is_empty() && kept.is_some_and(|kept| kept.body == found.body)
}

/// Shared conditional fetch + decoding + batched GraphQL `PullRequestReview.updatedAt`
/// resolution used by both mention observation and pull-request co-review.
pub(crate) fn fetch_surface(
    gh: &GitHub,
    surface: ObservedSurface,
    target_number: u64,
    kept: Option<&CachedValidator>,
    since: Option<&str>,
) -> Result<SurfaceRead, GitHubError> {
    let etag = kept.map(|kept| kept.etag.as_str());
    let response = match surface {
        ObservedSurface::IssueComments | ObservedSurface::PrIssueComments => {
            gh.list_issue_comments_conditional(target_number, etag, since)?
        }
        ObservedSurface::PrReviews => gh.list_pr_reviews_conditional(target_number, etag)?,
        ObservedSurface::PrReviewComments => {
            gh.list_pr_review_comments_conditional(target_number, etag, since)?
        }
    };
    let ConditionalList::Fresh {
        items,
        etag,
        multi_page,
        incomplete,
    } = response
    else {
        return Ok(SurfaceRead::Unchanged { renewed: None });
    };
    let validator = etag.map(|etag| validator_of(etag, &items));
    if let Some(found) = validator.as_ref().filter(|found| same_answer(kept, found)) {
        return Ok(SurfaceRead::Unchanged {
            renewed: Some(found.clone()),
        });
    }
    let mut parsed: Vec<ObservedSurfaceItem> = items
        .iter()
        .filter_map(|item| decode_surface_item(surface, target_number, item))
        .collect();
    // On `pr_reviews` `200 OK`, resolve batched GraphQL `updatedAt` strictly
    // BEFORE cursor filtering and sorting. Fails closed on any GraphQL error
    // or omitted review node.
    if surface == ObservedSurface::PrReviews && !parsed.is_empty() {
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
    Ok(SurfaceRead::Changed(SurfaceFetch {
        items: parsed,
        raw_json: items,
        validator,
        multi_page,
        incomplete,
    }))
}

fn decode_surface_item(
    surface: ObservedSurface,
    target_number: u64,
    value: &Value,
) -> Option<ObservedSurfaceItem> {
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
    match surface {
        ObservedSurface::IssueComments => Some(ObservedSurfaceItem {
            key: CommentKey::IssueComment(id),
            target_label: format!("issue #{target_number}"),
            thread_key: format!("issue:{target_number}"),
            thread_ref: ThreadRef::Issue(target_number),
            top_level_comment_id: None,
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
        ObservedSurface::PrIssueComments => Some(ObservedSurfaceItem {
            key: CommentKey::IssueComment(id),
            target_label: format!("PR #{target_number}"),
            thread_key: format!("pr:{target_number}"),
            thread_ref: ThreadRef::PullConversation(target_number),
            top_level_comment_id: None,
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
        ObservedSurface::PrReviews => Some(ObservedSurfaceItem {
            key: CommentKey::PrReview(id),
            target_label: format!("PR #{target_number} review"),
            thread_key: format!("pr:{target_number}"),
            thread_ref: ThreadRef::PullConversation(target_number),
            top_level_comment_id: None,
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
        ObservedSurface::PrReviewComments => {
            let in_reply_to_id = value["in_reply_to_id"].as_u64();
            let top_level = in_reply_to_id.unwrap_or(id);
            Some(ObservedSurfaceItem {
                key: CommentKey::PrReviewComment(id),
                target_label: format!("PR #{target_number} review thread"),
                thread_key: format!("pr-thread:{target_number}:{top_level}"),
                thread_ref: ThreadRef::PullReviewThread {
                    pr_number: target_number,
                    top_level_comment_id: top_level,
                },
                top_level_comment_id: Some(top_level),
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

/// Ensures collaborator permission entries exist in `cache` for every non-bot
/// writer.
pub(crate) fn ensure_roles(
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

fn encode_query_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn encode_path_segment(value: &str) -> String {
    encode_query_value(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comment_key_round_trips_and_rejects_malformed_inputs() {
        for (raw, expected) in [
            ("issue-comment:42", CommentKey::IssueComment(42)),
            ("pr-review:7", CommentKey::PrReview(7)),
            ("pr-review-comment:999", CommentKey::PrReviewComment(999)),
        ] {
            let parsed = CommentKey::parse(raw).unwrap();
            assert_eq!(parsed, expected);
            assert_eq!(parsed.to_string(), raw);
        }
        assert!(CommentKey::parse("issue-comment:").is_none());
        assert!(CommentKey::parse("issue-comment:abc").is_none());
        assert!(CommentKey::parse("unknown:1").is_none());
        assert!(CommentKey::parse("issue-comment: 1").is_none());
    }

    #[test]
    fn parse_next_link_finds_rel_next() {
        let mut headers = http::HeaderMap::new();
        headers.insert(
            http::header::LINK,
            "<https://api.github.com/repos/o/r/issues/1/comments?page=2>; rel=\"next\", <https://api.github.com/repos/o/r/issues/1/comments?page=5>; rel=\"last\""
                .parse()
                .unwrap(),
        );
        assert_eq!(
            parse_next_link(&headers).unwrap().to_string(),
            "https://api.github.com/repos/o/r/issues/1/comments?page=2"
        );
    }

    #[test]
    fn collaborator_role_distinguishes_admin_write_read_none_and_bot() {
        let admin = parse_collaborator_role(
            "alice",
            "/collaborators/alice/permission",
            &json!({"permission": "admin", "user": {"login": "alice", "type": "User", "permissions": {"admin": true, "push": true}}}),
        )
        .unwrap();
        assert_eq!(admin.permission, RepoPermission::Admin);
        assert!(!admin.is_bot);

        let write = parse_collaborator_role(
            "bob",
            "/collaborators/bob/permission",
            &json!({"permission": "write", "user": {"login": "bob", "type": "User"}}),
        )
        .unwrap();
        assert_eq!(write.permission, RepoPermission::Write);
        assert!(write.permission.can_write());
        assert!(!write.permission.is_admin());

        let bot = parse_collaborator_role(
            "dependabot[bot]",
            "/collaborators/dependabot/permission",
            &json!({"permission": "read", "user": {"login": "dependabot[bot]", "type": "Bot"}}),
        )
        .unwrap();
        assert_eq!(bot.permission, RepoPermission::Read);
        assert!(bot.is_bot);
    }

    #[test]
    fn graphql_actor_fails_closed_on_null_or_ghost() {
        assert!(matches!(
            parse_graphql_actor("IC_1", "editor", &Value::Null),
            Err(GitHubError::IncompleteOrDeletedEditor { .. })
        ));
        assert!(matches!(
            parse_graphql_actor(
                "IC_1",
                "editor",
                &json!({"__typename": "User", "login": "ghost"})
            ),
            Err(GitHubError::IncompleteOrDeletedEditor { .. })
        ));
        let bot = parse_graphql_actor(
            "IC_1",
            "editor",
            &json!({"__typename": "Bot", "login": "renovate"}),
        )
        .unwrap();
        assert!(bot.is_bot);
        assert_eq!(bot.login, "renovate[bot]");
    }

    #[test]
    fn graphql_actor_canonicalizes_bot_logins_without_conflating_users() {
        let unsuffixed_bot = parse_graphql_actor(
            "IC_2",
            "author",
            &json!({"__typename": "Bot", "login": "instruktai"}),
        )
        .unwrap();
        assert!(unsuffixed_bot.is_bot);
        assert_eq!(unsuffixed_bot.login, "instruktai[bot]");

        let suffixed_bot = parse_graphql_actor(
            "IC_2",
            "author",
            &json!({"__typename": "Bot", "login": "instruktai-author[bot]"}),
        )
        .unwrap();
        assert!(suffixed_bot.is_bot);
        assert_eq!(suffixed_bot.login, "instruktai-author[bot]");

        let same_name_user = parse_graphql_actor(
            "IC_2",
            "author",
            &json!({"__typename": "User", "login": "instruktai"}),
        )
        .unwrap();
        assert!(!same_name_user.is_bot);
        assert_eq!(same_name_user.login, "instruktai");
    }

    #[test]
    fn is_project_owner_admits_only_non_bot_admins_or_listed_write_approvers() {
        let approvers = vec!["Bob".to_owned(), "Reader".to_owned()];
        let role = |login: &str, permission: RepoPermission, is_bot: bool| CollaboratorRole {
            login: login.to_owned(),
            permission,
            is_bot,
        };
        assert!(is_project_owner(
            &role("alice", RepoPermission::Admin, false),
            "alice",
            &approvers
        ));
        assert!(is_project_owner(
            &role("bob", RepoPermission::Write, false),
            "bob",
            &approvers
        ));
        assert!(!is_project_owner(
            &role("reader", RepoPermission::Read, false),
            "reader",
            &approvers
        ));
        assert!(!is_project_owner(
            &role("carol", RepoPermission::Write, false),
            "carol",
            &approvers
        ));
        assert!(!is_project_owner(
            &role("bot[bot]", RepoPermission::Admin, true),
            "bot[bot]",
            &approvers
        ));
    }
}
