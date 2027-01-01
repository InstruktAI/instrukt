//! One HTTP exchange: authentication, canned and paused answers,
//! `ETag`s, the request record, and the helpers every route shares.

use std::collections::BTreeMap;
use std::sync::Mutex;

use serde_json::{Value, json};

use super::_apps::{app_login, auth_time, jwt_app};
use super::_front::{Front, lock_front};
use super::_model::State;
use super::_routes::route;
use super::{FixtureError, RecordedRequest, Result, failure};

enum ReplyBody {
    Json(Value),
    Raw {
        bytes: Vec<u8>,
        content_type: &'static str,
    },
}

pub(super) struct Reply {
    status: u16,
    body: Option<ReplyBody>,
    headers: Vec<(String, String)>,
}

impl Reply {
    pub(super) fn json(status: u16, body: Value) -> Self {
        Self {
            status,
            body: Some(ReplyBody::Json(body)),
            headers: Vec::new(),
        }
    }

    pub(super) fn raw(bytes: Vec<u8>, content_type: &'static str) -> Self {
        Self {
            status: 200,
            body: Some(ReplyBody::Raw {
                bytes,
                content_type,
            }),
            headers: Vec::new(),
        }
    }

    pub(super) fn ok(body: Value) -> Self {
        Self::json(200, body)
    }

    pub(super) fn created(body: Value) -> Self {
        Self::json(201, body)
    }

    pub(super) fn no_content() -> Self {
        Self {
            status: 204,
            body: None,
            headers: Vec::new(),
        }
    }

    pub(super) fn not_found() -> Self {
        Self::json(
            404,
            json!({"message": "Not Found", "documentation_url": "https://docs.github.com/rest"}),
        )
    }

    pub(super) fn invalid(message: &str) -> Self {
        Self::json(
            422,
            json!({"message": "Validation Failed", "errors": [{"message": message}]}),
        )
    }
}

pub(super) fn serve(
    mut request: tiny_http::Request,
    state: &Mutex<State>,
    front: &Mutex<Front>,
) -> Result<()> {
    let method = request.method().as_str().to_owned();
    let url = request.url().to_owned();
    let (path, query) = match url.split_once('?') {
        Some((path, query)) => (path.to_owned(), query.to_owned()),
        None => (url.clone(), String::new()),
    };
    let invalid_api_version = {
        let api_versions: Vec<&str> = request
            .headers()
            .iter()
            .filter(|h| {
                h.field
                    .as_str()
                    .as_str()
                    .eq_ignore_ascii_case("x-github-api-version")
            })
            .map(|h| h.value.as_str())
            .collect();
        (api_versions.len() > 1
            || api_versions
                .first()
                .is_some_and(|v| !matches!(*v, "2022-11-28" | "2026-03-10")))
        .then(|| api_versions.join(","))
    };
    let headers: BTreeMap<String, String> = request
        .headers()
        .iter()
        .map(|h| {
            (
                h.field.as_str().as_str().to_ascii_lowercase(),
                h.value.to_string(),
            )
        })
        .collect();
    let mut body = String::new();
    let read = request.as_reader().read_to_string(&mut body);
    let peer = request.remote_addr().copied();

    let mut guard = state
        .lock()
        .map_err(|_| FixtureError::Invalid("request state lock poisoned"))?;
    // Only a request on a connection the fake still relays reaches its
    // state. One whose connection `stop` closed is dropped unanswered; the
    // answer the HTTP server then writes meets a closed connection.
    if !peer.is_some_and(|peer| lock_front(front).relays_from(peer)) {
        return Ok(());
    }
    read.map_err(failure("read request body"))?;
    let canned = guard
        .canned
        .iter()
        .position(|c| {
            (c.method.is_empty() || c.method == method)
                && (path.ends_with(&c.path_suffix) || url.ends_with(&c.path_suffix))
        })
        .and_then(|at| guard.canned.remove(at));
    let authorization = headers
        .get("authorization")
        .map(String::as_str)
        .unwrap_or("");
    let now = auth_time(&guard.auth_clock)?;
    let jwt = jwt_app(authorization, now);
    let token = authorization.strip_prefix("Bearer ").and_then(|t| {
        guard
            .tokens
            .get(t)
            .filter(|token| token.expires > now)
            .map(|token| (token.app, t.to_owned()))
    });
    let app_id = jwt.or(token.as_ref().map(|(id, _)| *id));
    let jwt_endpoint = path == "/app"
        || path.starts_with("/app/installations/")
        || path.ends_with("/installation");
    // An App's record, an account's record, and public releases/assets are
    // answered without a credential.
    let public_app = method == "GET" && path.starts_with("/apps/");
    let public_account = method == "GET" && path.starts_with("/users/");
    let public_release = method == "GET"
        && (path.starts_with("/downloads/")
            || (path.starts_with("/repos/")
                && (path.ends_with("/releases")
                    || path.contains("/releases/tags/")
                    || path.ends_with("/actions/workflows/ci.yml/runs")
                    || path.contains("/git/ref/")
                    || path.contains("/git/tags/")
                    || path.contains("/compare/"))));
    let mut dispatch = || {
        let previous_token = std::mem::replace(
            &mut guard.active_token,
            token.as_ref().map(|(_, token)| token.clone()),
        );
        let previous_login =
            app_id.map(|id| std::mem::replace(&mut guard.login, app_login(id).into()));
        let result = route(&mut guard, &method, &path, &query, &body);
        guard.active_token = previous_token;
        if let Some(login) = previous_login {
            guard.login = login;
        }
        result
    };
    let mut reply = if let Some(given) = invalid_api_version {
        Reply::json(
            400,
            json!({
                "message": "Bad Request",
                "errors": format!(
                    "The version you specified in the \"X-GitHub-API-Version\" request header, \"{given}\", is not a supported version.",
                )
            }),
        )
    } else if jwt_endpoint && jwt.is_none()
        || (!jwt_endpoint && !public_app && !public_account && !public_release && token.is_none())
    {
        Reply::json(401, json!({"message":"Bad credentials"}))
    } else if public_app && jwt.is_none() && token.is_none() {
        Reply::not_found()
    } else {
        match canned {
            Some(canned) => {
                if canned.apply_first {
                    dispatch()?;
                }
                match canned.response {
                    Some(response) => Reply {
                        status: response.status,
                        body: Some(ReplyBody::Json(response.body)),
                        headers: response.headers,
                    },
                    None => {
                        guard.requests.push(RecordedRequest {
                            app_login: app_id.map(app_login),
                            method,
                            path,
                            query,
                            headers: headers
                                .into_iter()
                                .map(|(key, value)| {
                                    let value = if key == "authorization" {
                                        "<redacted>".into()
                                    } else {
                                        value
                                    };
                                    (key, value)
                                })
                                .collect(),
                            body,
                            status: 0,
                        });
                        drop(guard);
                        lock_front(front).close_relayed();
                        drop(request.into_writer());
                        return Ok(());
                    }
                }
            }
            None => dispatch()?,
        }
    };

    let payload: Option<(Vec<u8>, &'static str)> = reply.body.as_ref().map(|body| match body {
        ReplyBody::Json(value) => (
            value.to_string().into_bytes(),
            "application/json; charset=utf-8",
        ),
        ReplyBody::Raw {
            bytes,
            content_type,
        } => (bytes.clone(), *content_type),
    });
    let mut status = reply.status;
    if method == "GET" && status == 200 {
        // GitHub's validator covers the credential as well as the answer: one
        // kept from an earlier token never matches, whatever the content.
        let mut validated = token
            .as_ref()
            .map_or_else(Vec::new, |(_, token)| token.clone().into_bytes());
        validated.extend_from_slice(payload.as_ref().map_or(&[][..], |(b, _)| b.as_slice()));
        let etag = etag_of(&validated);
        if headers
            .get("if-none-match")
            .is_some_and(|given| given.split(',').any(|tag| same_etag(tag, &etag)))
        {
            status = 304;
        }
        reply.headers.push(("ETag".into(), etag));
    }
    let pause = guard
        .pauses
        .iter()
        .position(|p| p.method == method && path.ends_with(&p.path_suffix))
        .and_then(|at| guard.pauses.remove(at));
    let allowance = guard.allowance;
    guard.requests.push(RecordedRequest {
        app_login: app_id.map(app_login),
        method,
        path,
        query,
        headers: headers
            .into_iter()
            .map(|(key, value)| {
                let value = if key == "authorization" {
                    "<redacted>".into()
                } else {
                    value
                };
                (key, value)
            })
            .collect(),
        body,
        status,
    });
    drop(guard);

    let mut response = if status == 304 {
        tiny_http::Response::from_data(Vec::new()).with_status_code(status)
    } else if let Some((bytes, content_type)) = payload {
        tiny_http::Response::from_data(bytes)
            .with_status_code(status)
            .with_header(header("Content-Type", content_type)?)
    } else {
        tiny_http::Response::from_data(Vec::new()).with_status_code(status)
    };
    if !reply
        .headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("x-ratelimit-remaining"))
    {
        response.add_header(header("X-RateLimit-Limit", "5000")?);
        let (remaining, reset) = allowance.unzip();
        response.add_header(header(
            "X-RateLimit-Remaining",
            &remaining.unwrap_or(4999).to_string(),
        )?);
        if let Some(reset) = reset {
            response.add_header(header("X-RateLimit-Reset", &reset.to_string())?);
        }
    }
    for (name, value) in &reply.headers {
        response.add_header(header(name, value)?);
    }
    match pause {
        // A held response is answered from its own thread, so the fake
        // keeps serving every other request meanwhile, as GitHub does.
        Some(pause) => {
            std::thread::Builder::new()
                .spawn(move || {
                    if pause.reached.send(()).is_ok() {
                        // The test owns the response boundary; disconnect
                        // releases it even if an assertion in the test unwinds.
                        let _released = pause.released.recv();
                    }
                    let _sent = request.respond(response);
                })
                .map_err(failure("start paused response"))?;
        }
        None => {
            let _sent = request.respond(response);
        }
    }
    Ok(())
}

fn header(name: &str, value: &str) -> Result<tiny_http::Header> {
    tiny_http::Header::from_bytes(name.as_bytes(), value.as_bytes())
        .map_err(|_| FixtureError::Invalid("invalid HTTP header"))
}

fn etag_of(bytes: &[u8]) -> String {
    use std::hash::{DefaultHasher, Hash as _, Hasher as _};
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    format!("W/\"{:016x}\"", hasher.finish())
}

fn same_etag(given: &str, etag: &str) -> bool {
    let bare = |tag: &str| tag.trim().trim_start_matches("W/").to_owned();
    given.trim() == "*" || bare(given) == bare(etag)
}

pub(super) fn query_param<'q>(query: &'q str, name: &str) -> Option<&'q str> {
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(key, _)| *key == name)
        .map(|(_, value)| value)
}

/// Percent-decodes a path segment or query value.
pub(super) fn decode(segment: &str) -> String {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let escaped = (bytes[i] == b'%')
            .then(|| bytes.get(i + 1..i + 3))
            .flatten()
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match escaped {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Slices `items` by `per_page`/`page` and adds GitHub's `Link` header.
pub(super) fn paginate(base: &str, path: &str, query: &str, items: Vec<Value>) -> Reply {
    let per_page = query_param(query, "per_page")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(30)
        .clamp(1, 100);
    let page = query_param(query, "page")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1)
        .max(1);
    let last = items.len().div_ceil(per_page).max(1);
    let slice: Vec<Value> = items
        .into_iter()
        .skip((page - 1) * per_page)
        .take(per_page)
        .collect();
    let mut reply = Reply::ok(Value::Array(slice));
    if last > 1 {
        let link_to = |n: usize| {
            let mut params: Vec<String> = query
                .split('&')
                .filter(|p| !p.is_empty() && !p.starts_with("page=") && !p.starts_with("per_page="))
                .map(str::to_owned)
                .collect();
            params.push(format!("per_page={per_page}"));
            params.push(format!("page={n}"));
            format!("<{base}{path}?{}>", params.join("&"))
        };
        let mut links = Vec::new();
        if page < last {
            links.push(format!("{}; rel=\"next\"", link_to(page + 1)));
            links.push(format!("{}; rel=\"last\"", link_to(last)));
        }
        if page > 1 {
            links.push(format!("{}; rel=\"first\"", link_to(1)));
            links.push(format!("{}; rel=\"prev\"", link_to(page - 1)));
        }
        if !links.is_empty() {
            reply.headers.push(("Link".into(), links.join(", ")));
        }
    }
    reply
}
