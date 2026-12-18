//! GitHub's REST endpoints, routed by method and path.

use serde_json::{Value, json};

use super::_apps::{app_login, auth_time};
use super::_model::{
    ArtifactVersion, CLIENT_ASSOCIATION, Label, Pull, Repo, State, Status, StoredCheckRun,
    TokenRecord, actor,
};
use super::_projects::graphql;
use super::_routes_pulls::pull_route;
use super::_serve::{Reply, decode, paginate, paginate_wrapped, query_param};
use super::{Result, StatusState, failure};

pub(super) fn route(
    state: &mut State,
    method: &str,
    path: &str,
    query: &str,
    body: &str,
) -> Result<Reply> {
    if path == "/app" && method == "GET" {
        let id = match state.login.as_str() {
            "instruktai-author[bot]" => 2,
            "instruktai-reviewer[bot]" => 3,
            _ => 1,
        };
        return Ok(Reply::ok(
            json!({"id":id,"slug":app_login(id).trim_end_matches("[bot]")}),
        ));
    }
    if method == "GET"
        && let Some(slug) = path.strip_prefix("/apps/")
    {
        let slug = decode(slug);
        let id = match slug.as_str() {
            "instruktai" => 1,
            "instruktai-author" => 2,
            "instruktai-reviewer" => 3,
            _ => return Ok(Reply::not_found()),
        };
        return Ok(Reply::ok(json!({"id":id,"slug":slug})));
    }
    if let Some(login) = path.strip_prefix("/users/") {
        return Ok(if method == "GET" {
            let mut account = actor(login);
            if let Some(kind) = state.accounts.get(login) {
                account["type"] = kind.as_str().into();
            }
            Reply::ok(account)
        } else {
            Reply::not_found()
        });
    }
    if method == "POST"
        && path.starts_with("/app/installations/")
        && path.ends_with("/access_tokens")
    {
        let id = path
            .split('/')
            .nth(3)
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(1);
        let input: Value =
            serde_json::from_str(body).map_err(failure("decode installation request"))?;
        let expected = match state.login.as_str() {
            "instruktai-author[bot]" => 2,
            "instruktai-reviewer[bot]" => 3,
            _ => 1,
        };
        if id != expected {
            return Ok(Reply::not_found());
        }
        let expires = auth_time(&state.auth_clock)?
            .checked_add(jiff::SignedDuration::from_secs(3600))
            .map_err(failure("calculate token expiry"))?;
        let token = format!("app-token-{id}-{}", state.tokens.len() + 1);
        let held = state.installation_permissions(id);
        let exceeds =
            input["permissions"]
                .as_object()
                .into_iter()
                .flatten()
                .any(|(name, wanted)| {
                    held[name] != *wanted && !(wanted == "read" && held[name] == "write")
                });
        if exceeds {
            return Ok(Reply::invalid(
                "The permissions requested are not granted to this installation.",
            ));
        }
        let permissions: std::collections::BTreeMap<String, String> = input["permissions"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
            .collect();
        let has_repo_access = permissions
            .keys()
            .any(|key| key != "organization_projects" && key != "members");
        state.tokens.insert(
            token.clone(),
            TokenRecord {
                app_id: id,
                expires,
                has_repo_access,
                permissions,
            },
        );
        return Ok(Reply::created(
            json!({"token":token,"expires_at":expires.to_string(),"permissions":input["permissions"]}),
        ));
    }
    if method == "GET" && path == "/installation/repositories" {
        let has_repo_access = state
            .active_token
            .as_deref()
            .and_then(|t| state.tokens.get(t))
            .is_none_or(|rec| rec.has_repo_access);
        let repositories: Vec<Value> = if has_repo_access {
            state.repos.values().map(Repo::json).collect()
        } else {
            Vec::new()
        };
        return Ok(Reply::ok(json!({"repositories": repositories})));
    }
    if method == "POST" && path == "/graphql" {
        let input: Value = serde_json::from_str(body).unwrap_or(Value::Null);
        return graphql(state, &input);
    }
    let segments: Vec<String> = path
        .trim_start_matches('/')
        .split('/')
        .map(decode)
        .collect();
    let segs: Vec<&str> = segments.iter().map(String::as_str).collect();
    let input: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    if let ("GET", ["orgs", owner, "projectsV2", number, "fields"]) = (method, segs.as_slice()) {
        let base = state.base.clone();
        let Some(project) = state
            .projects
            .iter()
            .find(|p| p.owner == *owner && Some(p.number) == number.parse().ok())
        else {
            return Ok(Reply::not_found());
        };
        let items = project.rest_fields();
        let effective_query = match project.rest_fields_page_size {
            Some(cap) => {
                let requested = query_param(query, "per_page")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(30);
                let per_page = requested.min(cap).max(1);
                let mut params: Vec<String> = query
                    .split('&')
                    .filter(|p| !p.is_empty() && !p.starts_with("per_page="))
                    .map(str::to_owned)
                    .collect();
                params.push(format!("per_page={per_page}"));
                params.join("&")
            }
            None => query.to_owned(),
        };
        return Ok(paginate(&base, path, &effective_query, items));
    }
    if let ("POST", ["orgs", owner, "projectsV2", number, "views"]) = (method, segs.as_slice()) {
        let id = state.next_id();
        let Some(project) = state
            .projects
            .iter_mut()
            .find(|p| p.owner == *owner && Some(p.number) == number.parse().ok())
        else {
            return Ok(Reply::not_found());
        };
        let Some(columns) = input
            .get("vertical_group_by")
            .map_or(Some(Vec::new()), |v| v.as_array().cloned())
        else {
            return Ok(Reply::invalid("invalid columns"));
        };
        if columns.iter().any(|id| {
            !project
                .fields
                .iter()
                .any(|f| Some(f.database_id) == id.as_u64())
        }) {
            return Ok(Reply::invalid("unknown column field"));
        }
        let sort_by = match input.get("sort_by") {
            None => Vec::new(),
            Some(value) => match value.as_array() {
                Some(items) if !items.is_empty() => items.clone(),
                _ => return Ok(Reply::invalid("invalid sort configuration")),
            },
        };
        let mut unsupported_ids = Vec::new();
        for sort in &sort_by {
            let Some(pair) = sort.as_array().filter(|pair| pair.len() == 2) else {
                return Ok(Reply::invalid("invalid sort field or direction"));
            };
            let (Some(field_id), Some("asc" | "desc")) = (pair[0].as_u64(), pair[1].as_str())
            else {
                return Ok(Reply::invalid("invalid sort field or direction"));
            };
            if !project.has_rest_field_id(field_id) {
                unsupported_ids.push(field_id);
            }
        }
        if !unsupported_ids.is_empty() {
            return Ok(Reply::json(
                400,
                json!({"errors": {"unsupported_ids": unsupported_ids}}),
            ));
        }
        let view = project.add_view(
            id,
            input["name"].clone(),
            input["layout"].clone(),
            input["filter"].as_str().unwrap_or(""),
            Value::Array(columns),
            Value::Array(sort_by),
        );
        return Ok(Reply::created(view));
    }
    if let ("GET", ["orgs", org, "installation"]) = (method, segs.as_slice()) {
        return Ok(if state.org_installations.contains(*org) {
            Reply::ok(json!({"id":1,"app_id":1,"permissions":state.installation_permissions(1)}))
        } else {
            Reply::not_found()
        });
    }
    if let ("POST", ["orgs", org, "repos"]) = (method, segs.as_slice()) {
        return create_repo(state, org, &input);
    }
    if let ("GET", ["downloads", owner, name, tag, asset_name]) = (method, segs.as_slice()) {
        let full = format!("{owner}/{name}");
        return Ok(state
            .repos
            .get(&full)
            .and_then(|repo| repo.releases.get(*tag))
            .and_then(|release| {
                release
                    .assets
                    .iter()
                    .find(|asset| asset.name == *asset_name)
            })
            .map_or_else(Reply::not_found, |asset| {
                Reply::raw(asset.bytes.clone(), asset.content_type)
            }));
    }
    let ["repos", owner, name, rest @ ..] = segs.as_slice() else {
        return Ok(Reply::not_found());
    };
    let full = format!("{owner}/{name}");
    if !state.repos.contains_key(&full) {
        return Ok(Reply::not_found());
    }
    let base = state.base.clone();
    let login = state.login.clone();
    let number = |text: &str| text.parse::<u64>().ok();
    Ok(match (method, rest) {
        ("GET", ["installation"]) => {
            let id = match state.login.as_str() {
                "instruktai-author[bot]" => 2,
                "instruktai-reviewer[bot]" => 3,
                _ => 1,
            };
            Reply::ok(json!({"id":id,"app_id":id,"permissions":state.installation_permissions(id)}))
        }
        ("GET", []) => Reply::ok(state.repo(&full)?.json()),
        ("GET", ["releases"]) => {
            let items = state
                .repo(&full)?
                .releases
                .values()
                .map(|release| release.json(&base, &full))
                .collect();
            paginate(&base, path, query, items)
        }
        ("GET", ["releases", "tags", tag]) => match state.repo(&full)?.releases.get(*tag) {
            Some(release) => Reply::ok(release.json(&base, &full)),
            None => Reply::not_found(),
        },
        ("PATCH", []) => {
            if let Some(branch) = input["default_branch"].as_str() {
                state.repo(&full)?.default_branch = branch.to_owned();
            }
            Reply::ok(state.repo(&full)?.json())
        }
        ("GET", ["collaborators"]) => {
            let perm_filter = query_param(query, "permission").map(decode);
            let accounts = state.accounts.clone();
            let repo = state.repo(&full)?;
            let items = repo.collaborators_json(perm_filter.as_deref(), &accounts);
            let effective_query = match repo.collaborators_page_size {
                Some(cap) => {
                    let requested = query_param(query, "per_page")
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(30);
                    let per_page = requested.min(cap).max(1);
                    let mut params: Vec<String> = query
                        .split('&')
                        .filter(|p| !p.is_empty() && !p.starts_with("per_page="))
                        .map(str::to_owned)
                        .collect();
                    params.push(format!("per_page={per_page}"));
                    params.join("&")
                }
                None => query.to_owned(),
            };
            paginate(&base, path, &effective_query, items)
        }
        ("PUT", ["collaborators", invited]) => {
            let permission = input["permission"].as_str().unwrap_or("push").to_owned();
            state
                .repo(&full)?
                .collaborators
                .insert((*invited).to_owned(), permission.clone());
            Reply::created(json!({"invitee": actor(invited), "permissions": permission}))
        }
        ("GET", ["collaborators", login, "permission"]) => {
            let (canonical_login, permission) = {
                let repo = state.repo(&full)?;
                if let Some((key, explicit)) = repo
                    .permissions
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(login))
                {
                    (key.clone(), explicit.clone())
                } else if let Some((key, collab)) = repo
                    .collaborators
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(login))
                {
                    let norm = match collab.as_str() {
                        "admin" => "admin",
                        "push" | "write" | "maintain" => "write",
                        "none" => "none",
                        _ => "read",
                    }
                    .to_owned();
                    (key.clone(), norm)
                } else {
                    let mut assoc: Option<&str> = None;
                    for c in repo
                        .comments
                        .values()
                        .filter(|c| c.login.eq_ignore_ascii_case(login))
                    {
                        assoc = Some(c.association.as_str());
                    }
                    for c in repo
                        .pull_comments
                        .values()
                        .filter(|c| c.login.eq_ignore_ascii_case(login))
                    {
                        assoc = Some(c.association.as_str());
                    }
                    let norm = match assoc {
                        Some("OWNER") => "admin",
                        Some("MEMBER" | "COLLABORATOR") => "write",
                        _ => "read",
                    }
                    .to_owned();
                    ((*login).to_owned(), norm)
                }
            };
            let mut user = actor(&canonical_login);
            if let Some((_, kind)) = state
                .accounts
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(&canonical_login))
            {
                user["type"] = kind.as_str().into();
            }
            user["permissions"] = json!({
                "admin": permission == "admin",
                "push": matches!(permission.as_str(), "admin" | "write"),
                "pull": permission != "none",
            });
            Reply::ok(json!({"permission": permission, "user": user}))
        }
        ("GET", ["branches", branch @ ..]) => {
            let branch = branch.join("/");
            match state.repo(&full)?.branch_head(&branch) {
                Some(sha) => Reply::ok(json!({
                    "name": branch,
                    "commit": {"sha": sha},
                    "protected": false,
                    "protection": {
                        "enabled": false,
                        "required_status_checks": {
                            "enforcement_level": "off",
                            "contexts": [],
                            "checks": []
                        }
                    }
                })),
                None => Reply::not_found(),
            }
        }
        ("GET", ["rules", "branches", branch @ ..]) => {
            let branch = branch.join("/");
            match state.repo(&full)?.branch_head(&branch) {
                Some(_) => paginate(&base, path, query, Vec::new()),
                None => Reply::not_found(),
            }
        }
        ("GET", ["commits", sha, "status"]) => Reply::ok(state.repo(&full)?.combined_status(sha)),
        ("GET", ["commits", sha, "pulls"]) => {
            // The pull requests whose head is the commit, open or closed.
            let r = state.repo(&full)?;
            let items = r
                .issues
                .values()
                .filter(|i| {
                    i.pull
                        .as_ref()
                        .is_some_and(|p| r.branch_head(&p.head).as_deref() == Some(*sha))
                })
                .filter_map(|i| r.pull_json(&base, &full, i.number))
                .collect();
            paginate(&base, path, query, items)
        }
        ("GET", ["commits", sha, "check-runs"]) => {
            let check_name = query_param(query, "check_name").map(decode);
            let items = state
                .repo(&full)?
                .check_runs_filtered(sha, check_name.as_deref());
            paginate_wrapped(&base, path, query, items, |total, slice| {
                json!({
                    "total_count": total,
                    "check_runs": slice,
                })
            })
        }
        ("POST", ["check-runs"]) => {
            let Some(token) = state
                .active_token
                .as_deref()
                .and_then(|t| state.tokens.get(t))
                .filter(|rec| rec.permissions.get("checks").map(String::as_str) == Some("write"))
            else {
                return Ok(Reply::json(
                    403,
                    json!({"message": "Resource not accessible by integration"}),
                ));
            };
            let app_id = token.app_id;
            let app_slug = app_login(app_id).trim_end_matches("[bot]").to_owned();
            let Some(name) = input["name"].as_str().filter(|s| !s.is_empty()) else {
                return Ok(Reply::invalid("name is required"));
            };
            let Some(head_sha) = input["head_sha"].as_str().filter(|s| !s.is_empty()) else {
                return Ok(Reply::invalid("head_sha is required"));
            };
            let id = state.next_id();
            let status = input["status"].as_str().unwrap_or("queued").to_owned();
            let conclusion = input["conclusion"].as_str().map(str::to_owned);
            let external_id = input["external_id"].as_str().map(str::to_owned);
            let output_title = input["output"]["title"].as_str().map(str::to_owned);
            let output_summary = input["output"]["summary"].as_str().map(str::to_owned);
            let output_text = input["output"]["text"].as_str().map(str::to_owned);
            let stored = StoredCheckRun {
                id,
                name: name.to_owned(),
                head_sha: head_sha.to_owned(),
                status,
                conclusion,
                external_id,
                output_title,
                output_summary,
                output_text,
                app_id: Some(app_id),
                app_slug: Some(app_slug),
            };
            let response = stored.json();
            state
                .repo(&full)?
                .check_runs
                .entry(head_sha.to_owned())
                .or_default()
                .push(stored);
            Reply::created(response)
        }
        ("PATCH", ["check-runs", id]) => {
            let Some(token) = state
                .active_token
                .as_deref()
                .and_then(|t| state.tokens.get(t))
                .filter(|rec| rec.permissions.get("checks").map(String::as_str) == Some("write"))
            else {
                return Ok(Reply::json(
                    403,
                    json!({"message": "Resource not accessible by integration"}),
                ));
            };
            let caller_app_id = token.app_id;
            let Some(run_id) = number(id) else {
                return Ok(Reply::not_found());
            };
            let repo = state.repo(&full)?;
            let found = repo
                .check_runs
                .values_mut()
                .flat_map(|runs| runs.iter_mut())
                .find(|run| run.id == run_id);
            let Some(run) = found else {
                return Ok(Reply::not_found());
            };
            if run.app_id != Some(caller_app_id) {
                return Ok(Reply::json(
                    403,
                    json!({"message": "Resource not accessible by integration"}),
                ));
            }
            if let Some(name) = input["name"].as_str().filter(|s| !s.is_empty()) {
                run.name = name.to_owned();
            }
            if let Some(status) = input["status"].as_str().filter(|s| !s.is_empty()) {
                run.status = status.to_owned();
            }
            if let Some(conclusion) = input.get("conclusion") {
                run.conclusion = conclusion.as_str().map(str::to_owned);
            }
            if let Some(external_id) = input.get("external_id") {
                run.external_id = external_id.as_str().map(str::to_owned);
            }
            if let Some(output) = input.get("output").and_then(Value::as_object) {
                if let Some(title) = output.get("title").and_then(Value::as_str) {
                    run.output_title = Some(title.to_owned());
                }
                if let Some(summary) = output.get("summary").and_then(Value::as_str) {
                    run.output_summary = Some(summary.to_owned());
                }
                if let Some(text) = output.get("text").and_then(Value::as_str) {
                    run.output_text = Some(text.to_owned());
                }
            }
            Reply::ok(run.json())
        }
        ("GET", ["commits", sha, "statuses"]) => {
            let items = state.repo(&full)?.statuses_json(sha);
            paginate(&base, path, query, items)
        }
        ("POST", ["statuses", sha]) => {
            let Some(status) = input["state"].as_str().and_then(StatusState::parse) else {
                return Ok(Reply::invalid("state is required"));
            };
            let id = state.next_id();
            let now = state.now();
            let status = Status {
                id,
                context: input["context"].as_str().unwrap_or("default").to_owned(),
                state: status,
                description: input["description"].as_str().map(str::to_owned),
                target_url: input["target_url"].as_str().map(str::to_owned),
                creator: login.clone(),
                updated_at: now,
            };
            let value = json!({"id": id, "context": status.context, "state": status.state.as_str(), "description": status.description, "target_url": status.target_url, "creator": actor(&login)});
            match state.repo(&full)?.post_status(sha, status) {
                Ok(()) => Reply::created(value),
                Err(message) => Reply::invalid(&message),
            }
        }
        ("GET", ["issues"]) => list_issues(state, &base, &full, path, query)?,
        ("POST", ["issues"]) => {
            let Some(title) = input["title"].as_str() else {
                return Ok(Reply::invalid("title is required"));
            };
            let labels = string_list(&input["labels"]);
            let body = input["body"].as_str().unwrap_or("");
            let n = state.create_issue(&full, title, body, &labels, &login)?;
            Reply::created(
                state
                    .repo(&full)?
                    .issue_json(&base, &full, n)
                    .unwrap_or_default(),
            )
        }
        ("GET", ["issues", "comments", id]) => match number(id).and_then(|id| {
            state
                .repos
                .get_mut(&full)?
                .comments
                .get(&id)
                .map(|c| c.json(&base, &full))
        }) {
            Some(value) => Reply::ok(value),
            None => Reply::not_found(),
        },
        ("PATCH", ["issues", "comments", id]) => {
            let now = state.now();
            let r = state.repo(&full)?;
            let Some(comment) = number(id).and_then(|id| r.comments.get_mut(&id)) else {
                return Ok(Reply::not_found());
            };
            if let Some(body) = input["body"].as_str() {
                comment.body = body.to_owned();
                comment.updated_at = now;
            }
            Reply::ok(comment.json(&base, &full))
        }
        ("DELETE", ["issues", "comments", id]) => {
            match number(id).and_then(|id| state.repos.get_mut(&full)?.comments.remove(&id)) {
                Some(_) => Reply::no_content(),
                None => Reply::not_found(),
            }
        }
        (_, ["issues", n, tail @ ..]) => {
            let Some(n) = number(n).filter(|n| {
                state
                    .repos
                    .get(&full)
                    .is_some_and(|r| r.issues.contains_key(n))
            }) else {
                return Ok(Reply::not_found());
            };
            issue_route(
                state,
                Resource {
                    method,
                    base: &base,
                    full: &full,
                    n,
                    tail,
                    path,
                    query,
                    input: &input,
                    login: &login,
                },
            )?
        }
        ("GET", ["labels"]) => {
            let items = state
                .repo(&full)?
                .labels
                .values()
                .map(Label::json)
                .collect();
            paginate(&base, path, query, items)
        }
        ("POST", ["labels"]) => {
            let Some(name) = input["name"].as_str() else {
                return Ok(Reply::invalid("name is required"));
            };
            let id = state.next_id();
            let r = state.repo(&full)?;
            if r.labels.contains_key(name) {
                return Ok(Reply::invalid("already_exists"));
            }
            let label = Label {
                id,
                name: name.to_owned(),
                color: input["color"].as_str().unwrap_or("ededed").to_owned(),
                description: input["description"].as_str().map(str::to_owned),
            };
            let value = label.json();
            r.labels.insert(name.to_owned(), label);
            Reply::created(value)
        }
        ("GET", ["labels", label]) => match state.repo(&full)?.labels.get(*label) {
            Some(label) => Reply::ok(label.json()),
            None => Reply::not_found(),
        },
        ("PATCH", ["labels", label]) => {
            let r = state.repo(&full)?;
            let Some(mut existing) = r.labels.remove(*label) else {
                return Ok(Reply::not_found());
            };
            if let Some(new_name) = input["new_name"].as_str() {
                existing.name = new_name.to_owned();
                for issue in r.issues.values_mut() {
                    for l in &mut issue.labels {
                        if l == label {
                            *l = new_name.to_owned();
                        }
                    }
                }
            }
            if let Some(color) = input["color"].as_str() {
                existing.color = color.to_owned();
            }
            if let Some(description) = input["description"].as_str() {
                existing.description = Some(description.to_owned());
            }
            let value = existing.json();
            r.labels.insert(existing.name.clone(), existing);
            Reply::ok(value)
        }
        ("DELETE", ["labels", label]) => {
            let r = state.repo(&full)?;
            if r.labels.remove(*label).is_none() {
                return Ok(Reply::not_found());
            }
            for issue in r.issues.values_mut() {
                issue.labels.retain(|l| l != label);
            }
            Reply::no_content()
        }
        ("GET", ["pulls"]) => {
            let wanted = query_param(query, "state").unwrap_or("open");
            let head = query_param(query, "head").map(decode);
            let r = state.repo(&full)?;
            let ascending = query_param(query, "direction") == Some("asc");
            let mut numbers: Vec<u64> = r
                .issues
                .values()
                .filter(|i| i.pull.is_some())
                .filter(|i| wanted == "all" || i.state == wanted)
                .filter(|i| {
                    head.as_deref().is_none_or(|h| {
                        let branch = h.split_once(':').map_or(h, |(_, b)| b);
                        i.pull.as_ref().is_some_and(|p| p.head == branch)
                    })
                })
                .map(|i| i.number)
                .collect();
            // GitHub's default order is newest created first.
            if !ascending {
                numbers.reverse();
            }
            let items = numbers
                .into_iter()
                .filter_map(|n| r.pull_json(&base, &full, n))
                .collect();
            paginate(&base, path, query, items)
        }
        ("POST", ["pulls"]) => {
            let (Some(title), Some(head), Some(base_ref)) = (
                input["title"].as_str(),
                input["head"].as_str(),
                input["base"].as_str(),
            ) else {
                return Ok(Reply::invalid("title, head and base are required"));
            };
            let head = head.split_once(':').map_or(head, |(_, b)| b).to_owned();
            if state.repo(&full)?.branch_head(&head).is_none() {
                return Ok(Reply::invalid(&format!(
                    "head branch {head} does not exist"
                )));
            }
            let body = input["body"].as_str().unwrap_or("").to_owned();
            let n = state.create_issue(&full, title, &body, &[], &login)?;
            let r = state.repo(&full)?;
            if let Some(issue) = r.issues.get_mut(&n) {
                let mut pull = Pull::new(head, base_ref.to_owned());
                pull.draft = input["draft"] == json!(true);
                issue.pull = Some(pull);
            }
            Reply::created(r.pull_json(&base, &full, n).unwrap_or_default())
        }
        ("GET", ["pulls", "comments", id]) => match number(id).and_then(|id| {
            state
                .repos
                .get_mut(&full)?
                .pull_comments
                .get(&id)
                .map(|c| c.json(&base, &full))
        }) {
            Some(value) => Reply::ok(value),
            None => Reply::not_found(),
        },
        ("PATCH", ["pulls", "comments", id]) => {
            let now = state.now();
            let r = state.repo(&full)?;
            let Some(comment) = number(id).and_then(|id| r.pull_comments.get_mut(&id)) else {
                return Ok(Reply::not_found());
            };
            if let Some(body) = input["body"].as_str() {
                comment.body = body.to_owned();
                comment.updated_at = now;
            }
            Reply::ok(comment.json(&base, &full))
        }
        ("DELETE", ["pulls", "comments", id]) => {
            match number(id).and_then(|id| state.repos.get_mut(&full)?.pull_comments.remove(&id)) {
                Some(_) => Reply::no_content(),
                None => Reply::not_found(),
            }
        }
        (_, ["pulls", n, tail @ ..]) => {
            let Some(n) = number(n).filter(|n| {
                state
                    .repos
                    .get(&full)
                    .and_then(|r| r.issues.get(n))
                    .is_some_and(|i| i.pull.is_some())
            }) else {
                return Ok(Reply::not_found());
            };
            pull_route(
                state,
                Resource {
                    method,
                    base: &base,
                    full: &full,
                    n,
                    tail,
                    path,
                    query,
                    input: &input,
                    login: &login,
                },
            )?
        }
        _ => Reply::not_found(),
    })
}

/// `POST /orgs/{org}/repos`: a private repository, empty, its bare remote
/// initialised where the test serves remotes; a name the organisation
/// already holds is GitHub's 422.
fn create_repo(state: &mut State, org: &str, input: &Value) -> Result<Reply> {
    let Some(name) = input["name"].as_str() else {
        return Ok(Reply::invalid("name is missing"));
    };
    let full = format!("{org}/{name}");
    if state.repos.contains_key(&full) {
        return Ok(Reply::json(
            422,
            json!({"message":"Repository creation failed.","errors":[{"resource":"Repository","code":"custom","field":"name","message":"name already exists on this account"}]}),
        ));
    }
    let id = state.next_id();
    let mut repo = Repo::new(id, org, name);
    // GitHub creates a public repository unless `private` is true.
    repo.public = input["private"] != true;
    let body = repo.json();
    state.repos.insert(full, repo);
    if let Some(remotes) = &state.remotes {
        let remote = remotes.join(org).join(format!("{name}.git"));
        instrukt_core::fsx::create_dir_all(&remote).map_err(failure("create bare remote"))?;
        // The real git client pushes to this bare repository.
        crate::repo::git(
            &remote,
            ["init", "--bare", "--quiet", "--initial-branch=main"],
        )
        .map_err(failure("initialize bare remote"))?;
    }
    Ok(Reply::created(body))
}

fn string_list(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    item.as_str()
                        .or_else(|| item["name"].as_str())
                        .map(str::to_owned)
                })
                .collect()
        })
        .unwrap_or_default()
}

fn list_issues(
    state: &mut State,
    base: &str,
    full: &str,
    path: &str,
    query: &str,
) -> Result<Reply> {
    let wanted = query_param(query, "state").unwrap_or("open");
    let labels: Vec<String> = query_param(query, "labels")
        .map(|l| decode(l).split(',').map(str::to_owned).collect())
        .unwrap_or_default();
    let r = state.repo(full)?;
    let mut numbers: Vec<u64> = r
        .issues
        .values()
        .filter(|i| wanted == "all" || i.state == wanted)
        .filter(|i| labels.iter().all(|l| i.labels.contains(l)))
        .map(|i| i.number)
        .collect();
    // GitHub's default order: newest created first.
    numbers.reverse();
    let items = numbers
        .into_iter()
        .filter_map(|n| r.issue_json(base, full, n))
        .collect();
    Ok(paginate(base, path, query, items))
}

pub(super) struct Resource<'a> {
    pub(super) method: &'a str,
    pub(super) base: &'a str,
    pub(super) full: &'a str,
    pub(super) n: u64,
    pub(super) tail: &'a [&'a str],
    pub(super) path: &'a str,
    pub(super) query: &'a str,
    pub(super) input: &'a Value,
    pub(super) login: &'a str,
}

fn issue_route(state: &mut State, resource: Resource<'_>) -> Result<Reply> {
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
    let issue_reply = |state: &mut State| -> Result<Reply> {
        Ok(Reply::ok(
            state
                .repo(full)?
                .issue_json(base, full, n)
                .unwrap_or_default(),
        ))
    };
    Ok(match (method, tail) {
        ("GET", []) => issue_reply(state)?,
        ("PATCH", []) => {
            let r = state.repo(full)?;
            if !r.issues.contains_key(&n) {
                return Ok(Reply::not_found());
            }
            let next_type = if let Some(type_val) = input.get("type") {
                if type_val.is_null() {
                    Some(None)
                } else if let Some(type_name) = type_val.as_str() {
                    if r.supported_issue_types.contains(type_name) {
                        Some(Some(type_name.to_owned()))
                    } else if r.refuse_unsupported_issue_types {
                        return Ok(Reply::invalid(&format!(
                            "Issue type `{type_name}` is not available for this repository"
                        )));
                    } else {
                        // GitHub can silently omit an unsupported `type` on PATCH.
                        None
                    }
                } else {
                    return Ok(Reply::invalid("type must be a string or null"));
                }
            } else {
                None
            };
            let labels_update = input.get("labels").map(string_list);
            let title_update = input["title"].as_str().map(str::to_owned);
            let body_update = input["body"].as_str().map(str::to_owned);
            let state_update = input["state"].as_str().map(str::to_owned);
            let mutated = next_type.is_some()
                || labels_update.is_some()
                || title_update.is_some()
                || body_update.is_some()
                || state_update.is_some();
            if mutated {
                let now = state.now();
                let id_seed = labels_update.as_ref().map(|_| state.next_id());
                let r = state.repo(full)?;
                if let (Some(labels), Some(seed)) = (labels_update, id_seed) {
                    r.ensure_labels(&labels, seed);
                    if let Some(issue) = r.issues.get_mut(&n) {
                        issue.labels = labels;
                    }
                }
                let Some(issue) = r.issues.get_mut(&n) else {
                    return Ok(Reply::not_found());
                };
                if let Some(issue_type) = next_type {
                    issue.issue_type = issue_type;
                }
                if let Some(title) = title_update {
                    issue.title = title;
                }
                if let Some(body) = body_update {
                    issue.body = body;
                }
                if let Some(new_state) = state_update {
                    if new_state != issue.state {
                        issue.closed_at = (new_state == "closed").then(|| now.clone());
                    }
                    issue.state = new_state;
                    issue.state_reason =
                        match (issue.state.as_str(), input["state_reason"].as_str()) {
                            (_, Some(reason)) => Some(reason.to_owned()),
                            ("closed", None) => Some("completed".into()),
                            ("open", None) => Some("reopened".into()),
                            _ => None,
                        };
                }
                issue.updated_at = now;
            }
            issue_reply(state)?
        }
        ("GET", ["comments"]) => {
            // `since`: only comments updated at or after it.
            let since = query_param(query, "since").map(decode);
            let items = state
                .repo(full)?
                .comments
                .values()
                .filter(|c| c.issue == n)
                .filter(|c| {
                    since
                        .as_deref()
                        .is_none_or(|since| c.updated_at.as_str() >= since)
                })
                .map(|c| c.json(base, full))
                .collect();
            paginate(base, path, query, items)
        }
        ("POST", ["comments"]) => {
            let Some(body) = input["body"].as_str() else {
                return Ok(Reply::invalid("body is required"));
            };
            match state.create_comment(full, n, login, CLIENT_ASSOCIATION, body) {
                Some(id) => Reply::created(
                    state
                        .repo(full)?
                        .comments
                        .get(&id)
                        .map(|c| c.json(base, full))
                        .unwrap_or_default(),
                ),
                None => Reply::not_found(),
            }
        }
        ("GET", ["events"]) => {
            let items = state.repo(full)?.issues[&n].events.clone();
            paginate(base, path, query, items)
        }
        ("GET", ["labels"]) => {
            let r = state.repo(full)?;
            let items = r.issues[&n]
                .labels
                .iter()
                .map(|l| r.label_json(l))
                .collect();
            paginate(base, path, query, items)
        }
        ("POST" | "PUT", ["labels"]) => {
            let labels = string_list(input.get("labels").unwrap_or(input));
            let id_seed = state.next_id();
            let now = state.now();
            let r = state.repo(full)?;
            r.ensure_labels(&labels, id_seed);
            if let Some(issue) = r.issues.get_mut(&n) {
                if method == "PUT" {
                    issue.labels.clear();
                }
                for label in labels {
                    if !issue.labels.contains(&label) {
                        issue.labels.push(label);
                    }
                }
                issue.updated_at = now;
            }
            let items = r.issues[&n]
                .labels
                .iter()
                .map(|l| r.label_json(l))
                .collect();
            Reply::ok(Value::Array(items))
        }
        ("DELETE", ["labels"]) => {
            let now = state.now();
            if let Some(issue) = state.repo(full)?.issues.get_mut(&n) {
                issue.labels.clear();
                issue.updated_at = now;
            }
            Reply::no_content()
        }
        ("DELETE", ["labels", label]) => {
            let now = state.now();
            let r = state.repo(full)?;
            let Some(issue) = r.issues.get_mut(&n) else {
                return Ok(Reply::not_found());
            };
            if !issue.labels.iter().any(|l| l == label) {
                return Ok(Reply::not_found());
            }
            issue.labels.retain(|l| l != label);
            issue.updated_at = now;
            let items = r.issues[&n]
                .labels
                .iter()
                .map(|l| r.label_json(l))
                .collect();
            Reply::ok(Value::Array(items))
        }
        ("GET", ["sub_issues"]) => {
            let r = state.repo(full)?;
            let items = r.issues[&n]
                .sub_issues
                .iter()
                .filter_map(|child| r.issue_json(base, full, *child))
                .collect();
            paginate(base, path, query, items)
        }
        ("POST", ["sub_issues"]) => {
            let Some(child) = input["sub_issue_id"]
                .as_u64()
                .and_then(|id| number_of(state.repos.get(full)?, id))
            else {
                return Ok(Reply::invalid(
                    "sub_issue_id names no issue of this repository",
                ));
            };
            let r = state.repo(full)?;
            if child == n || r.issues[&n].pull.is_some() || r.issues[&child].pull.is_some() {
                return Ok(Reply::invalid("invalid sub-issue relationship"));
            }
            if r.issues[&child].parent.is_some() && input["replace_parent"] != json!(true) {
                return Ok(Reply::invalid("the issue already has a parent"));
            }
            if let Some(old) = r.issues[&child].parent
                && let Some(old) = r.issues.get_mut(&old)
            {
                old.sub_issues.retain(|c| *c != child);
            }
            if let Some(issue) = r.issues.get_mut(&child) {
                issue.parent = Some(n);
            }
            if let Some(issue) = r.issues.get_mut(&n)
                && !issue.sub_issues.contains(&child)
            {
                issue.sub_issues.push(child);
            }
            Reply::created(r.issue_json(base, full, n).unwrap_or_default())
        }
        ("DELETE", ["sub_issue"]) => {
            let Some(child) = input["sub_issue_id"]
                .as_u64()
                .and_then(|id| number_of(state.repos.get(full)?, id))
            else {
                return Ok(Reply::not_found());
            };
            let r = state.repo(full)?;
            if !r
                .issues
                .get(&n)
                .is_some_and(|parent| parent.sub_issues.contains(&child))
            {
                return Ok(Reply::not_found());
            }
            if let Some(issue) = r.issues.get_mut(&n) {
                issue.sub_issues.retain(|c| *c != child);
            }
            if let Some(issue) = r.issues.get_mut(&child)
                && issue.parent == Some(n)
            {
                issue.parent = None;
            }
            issue_reply(state)?
        }
        ("GET", ["parent"]) => {
            let r = state.repo(full)?;
            match r.issues[&n]
                .parent
                .and_then(|p| r.issue_json(base, full, p))
            {
                Some(value) => Reply::ok(value),
                None => Reply::not_found(),
            }
        }
        ("GET", ["dependencies", "blocked_by"]) => {
            let r = state.repo(full)?;
            let items = r.issues[&n]
                .blocked_by
                .iter()
                .filter_map(|b| r.issue_json(base, full, *b))
                .collect();
            paginate(base, path, query, items)
        }
        ("POST", ["dependencies", "blocked_by"]) => {
            let Some(blocker) = input["issue_id"]
                .as_u64()
                .and_then(|id| number_of(state.repos.get(full)?, id))
            else {
                return Ok(Reply::invalid("issue_id names no issue of this repository"));
            };
            let r = state.repo(full)?;
            if blocker == n || r.issues[&n].pull.is_some() || r.issues[&blocker].pull.is_some() {
                return Ok(Reply::invalid("invalid issue dependency"));
            }
            if let Some(issue) = r.issues.get_mut(&n)
                && !issue.blocked_by.contains(&blocker)
            {
                issue.blocked_by.push(blocker);
            }
            Reply::created(
                state
                    .repo(full)?
                    .issue_json(base, full, n)
                    .unwrap_or_default(),
            )
        }
        ("DELETE", ["dependencies", "blocked_by", id]) => {
            let Some(blocker) = id
                .parse::<u64>()
                .ok()
                .and_then(|id| number_of(state.repos.get(full)?, id))
            else {
                return Ok(Reply::not_found());
            };
            let r = state.repo(full)?;
            if !r
                .issues
                .get(&n)
                .is_some_and(|issue| issue.blocked_by.contains(&blocker))
            {
                return Ok(Reply::not_found());
            }
            if let Some(issue) = r.issues.get_mut(&n) {
                issue.blocked_by.retain(|b| *b != blocker);
            }
            issue_reply(state)?
        }
        ("GET", ["artifacts"]) => {
            let kind = query_param(query, "type");
            let items = state.repo(full)?.issues[&n]
                .artifacts
                .values()
                .filter(|a| kind.is_none_or(|k| a.kind == k))
                .map(|a| a.json(full, n))
                .collect();
            paginate(base, path, query, items)
        }
        ("POST", ["artifacts"]) => {
            let (Some(kind), Some(name)) = (input["type"].as_str(), input["name"].as_str()) else {
                return Ok(Reply::invalid("type and name are required"));
            };
            if !matches!(kind, "generic" | "plan" | "embedded_html" | "link") {
                return Ok(Reply::invalid("type is not an artifact type"));
            }
            let body = input["body"].as_str().unwrap_or("");
            let Some(number) = state.create_artifact(full, n, login, kind, name, &[body])? else {
                return Ok(Reply::not_found());
            };
            let value = state.repo(full)?.issues[&n].artifacts[&number].json(full, n);
            Reply::created(value)
        }
        (_, ["artifacts", a]) => {
            let now = state.now();
            let r = state.repo(full)?;
            let Some(issue) = r.issues.get_mut(&n) else {
                return Ok(Reply::not_found());
            };
            let Some(a) = a
                .parse::<u64>()
                .ok()
                .filter(|a| issue.artifacts.contains_key(a))
            else {
                return Ok(Reply::not_found());
            };
            match method {
                "GET" => {
                    // Versions newest first, paged as GitHub pages them.
                    let artifact = &issue.artifacts[&a];
                    let per_page = query_param(query, "per_page")
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(30)
                        .clamp(1, 100);
                    let page = query_param(query, "page")
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(1)
                        .max(1);
                    let Value::Array(all) = artifact.versions_json() else {
                        return Ok(Reply::not_found());
                    };
                    let total = all.len();
                    let versions: Vec<Value> = all
                        .into_iter()
                        .skip((page - 1) * per_page)
                        .take(per_page)
                        .collect();
                    Reply::ok(json!({
                        "artifact": artifact.json(full, n),
                        "versions": versions,
                        "has_next_page": page * per_page < total,
                        "total_count": total,
                    }))
                }
                "PATCH" => {
                    let Some(artifact) = issue.artifacts.get_mut(&a) else {
                        return Ok(Reply::not_found());
                    };
                    let version = artifact.versions.last().map_or(0, |v| v.version) + 1;
                    let name = input["name"].as_str().unwrap_or(&artifact.name).to_owned();
                    artifact.name.clone_from(&name);
                    artifact.versions.push(ArtifactVersion {
                        version,
                        name,
                        body: input["body"].as_str().unwrap_or("").to_owned(),
                        created_at: now.clone(),
                        login: login.to_owned(),
                    });
                    artifact.updated_at = now;
                    artifact.updated_by = login.to_owned();
                    Reply::ok(artifact.json(full, n))
                }
                "DELETE" => {
                    issue.artifacts.remove(&a);
                    Reply::no_content()
                }
                _ => Reply::not_found(),
            }
        }
        _ => Reply::not_found(),
    })
}

/// The number of the issue whose REST `id` is `id`.
fn number_of(repo: &Repo, id: u64) -> Option<u64> {
    repo.issues.values().find(|i| i.id == id).map(|i| i.number)
}
