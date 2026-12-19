//! Pull request endpoints.
use super::_model::{CLIENT_ASSOCIATION, REVIEW_BODY_LIMIT, State, actor};
use super::_routes::Resource;
use super::_serve::{Reply, decode, paginate, query_param};
use super::Result;
use serde_json::json;

pub(super) fn pull_route(state: &mut State, resource: Resource<'_>) -> Result<Reply> {
    let Resource {
        method,
        base,
        full,
        n,
        tail,
        path,
        query,
        input,
        login,
    } = resource;
    Ok(match (method, tail) {
        ("GET", []) => Reply::ok(
            state
                .repo(full)?
                .pull_json(base, full, n)
                .unwrap_or_default(),
        ),
        ("PATCH", []) => {
            let now = state.now();
            let r = state.repo(full)?;
            if let Some(issue) = r.issues.get_mut(&n) {
                if let Some(title) = input["title"].as_str() {
                    issue.title = title.to_owned();
                }
                if let Some(body) = input["body"].as_str() {
                    issue.body = body.to_owned();
                }
                if let Some(new_state) = input["state"].as_str() {
                    issue.closed_at = (new_state == "closed").then(|| now.clone());
                    issue.state = new_state.to_owned();
                }
                issue.updated_at = now;
            }
            Reply::ok(r.pull_json(base, full, n).unwrap_or_default())
        }
        ("GET", ["comments"]) => {
            let since = query_param(query, "since").map(decode);
            let items = state
                .repo(full)?
                .pull_comments
                .values()
                .filter(|c| c.pull == n)
                .filter(|c| {
                    since
                        .as_deref()
                        .is_none_or(|since| c.updated_at.as_str() >= since)
                })
                .map(|c| c.json(base, full))
                .collect();
            paginate(base, path, query, items)
        }
        ("POST", ["comments", top_id, "replies"]) => {
            let Some(body) = input["body"].as_str() else {
                return Ok(Reply::invalid("body is required"));
            };
            let Some(top_id) = top_id.parse::<u64>().ok() else {
                return Ok(Reply::not_found());
            };
            let valid_root = state
                .repo(full)?
                .pull_comments
                .get(&top_id)
                .is_some_and(|c| c.pull == n && c.in_reply_to_id.is_none());
            if !valid_root {
                return Ok(Reply::not_found());
            }
            match state.create_pull_comment(full, n, login, CLIENT_ASSOCIATION, body, Some(top_id))
            {
                Some(id) => Reply::created(
                    state
                        .repo(full)?
                        .pull_comments
                        .get(&id)
                        .map(|c| c.json(base, full))
                        .unwrap_or_default(),
                ),
                None => Reply::not_found(),
            }
        }
        ("GET", ["files"]) => {
            let files = state
                .repo(full)?
                .issues
                .get(&n)
                .and_then(|issue| issue.pull.as_ref())
                .map(|p| p.files.clone())
                .unwrap_or_default();
            paginate(base, path, query, files)
        }
        ("GET", ["reviews"]) => {
            let reviews = state.repo(full)?.issues[&n]
                .pull
                .as_ref()
                .map(|p| p.reviews.clone())
                .unwrap_or_default();
            paginate(base, path, query, reviews)
        }
        ("GET", ["reviews", id]) => {
            let repo = state.repo(full)?;
            let review = id.parse::<u64>().ok().and_then(|id| {
                repo.issues
                    .get(&n)?
                    .pull
                    .as_ref()
                    .and_then(|p| p.reviews.iter().find(|r| r["id"] == id).cloned())
            });
            match review {
                Some(review) => Reply::ok(review),
                None => Reply::not_found(),
            }
        }
        ("POST", ["reviews"]) => {
            if matches!(input["event"].as_str(), Some("APPROVE" | "REQUEST_CHANGES"))
                && state.repo(full)?.issues[&n].login == login
            {
                return Ok(Reply::invalid("Can not review your own pull request"));
            }
            if input["body"]
                .as_str()
                .is_some_and(|body| body.chars().count() > REVIEW_BODY_LIMIT)
            {
                return Ok(Reply::invalid(
                    "Body is too long (maximum is 65536 characters)",
                ));
            }
            let id = state.next_id();
            let now = state.now();
            let review_state = match input["event"].as_str() {
                Some("APPROVE") => "APPROVED",
                Some("REQUEST_CHANGES") => "CHANGES_REQUESTED",
                Some("COMMENT") => "COMMENTED",
                _ => "PENDING",
            };
            let review = json!({
                "id": id,
                "node_id": format!("PRR_{id}"),
                "user": actor(login),
                "body": input["body"].as_str().unwrap_or(""),
                "state": review_state,
                "commit_id": input["commit_id"],
                "submitted_at": now,
                "html_url": format!("https://github.test/{full}/pull/{n}#pullrequestreview-{id}"),
                "pull_request_url": format!("{base}/repos/{full}/pulls/{n}"),
            });
            if let Some(pull) = state
                .repo(full)?
                .issues
                .get_mut(&n)
                .and_then(|i| i.pull.as_mut())
            {
                pull.reviews.push(review.clone());
            }
            Reply::ok(review)
        }
        _ => Reply::not_found(),
    })
}
