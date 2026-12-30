//! Loopback HTTP/1.1 + SSE server for one website chat connector
//! (`project/instrukt/spec/feature/company/embedded-chat`).
//!
//! Serves strictly under `/chat/<connector-key>` on `127.0.0.1:<listen_port>`:
//! - `GET  /chat/<key>/widget.js`      (embedded Shadow DOM script + ETag/Cache-Control)
//! - `OPTIONS /chat/<key>/{messages,stream}` (fail-closed CORS preflight)
//! - `POST /chat/<key>/messages`       (lazy session creation + idempotent intake)
//! - `GET  /chat/<key>/stream`         (unbuffered SSE with Bearer + Last-Event-ID + 15s keepalive)
//! - `GET  /chat/<key>/verify/<token>` (non-mutating SafeLinks-safe confirm form)
//! - `POST /chat/<key>/verify/<token>` (delegated verification + live SSE resume + event handoff)

use std::collections::BTreeSet;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use futures_util::stream;
use http::header::{self, HeaderName, HeaderValue};
use http::{Method, Request, Response, StatusCode};
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full, Limited, StreamBody};
use hyper::body::{Frame, Incoming as HyperIncoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use instrukt_connector::{Clock, Inbox, Incoming};
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch};

use super::_hub::{
    HubFull, SSE_KEEPALIVE_INTERVAL, SseFrame, WebsiteChatHub, WireMessage, WireVerified,
};
use super::_markdown::RenderPolicy;
use super::_store::{self, HISTORY_REPLAY_LIMIT};
use super::_verification::{VerifyRefused, VisitorVerification};

/// Embedded single-script Shadow DOM widget served at `GET /chat/<key>/widget.js`.
pub const WIDGET_JS: &str = include_str!("assets/widget.js");

/// Maximum JSON request body accepted on `POST /messages`.
pub const MAX_MESSAGE_BODY_BYTES: usize = 16 * 1024;

/// Maximum visitor message text length in characters.
pub const MAX_MESSAGE_TEXT_CHARS: usize = 4096;

/// Maximum `client_id` length in characters.
pub const MAX_CLIENT_ID_CHARS: usize = 128;

/// Maximum time allowed to receive HTTP request headers on a connection.
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);

/// Maximum concurrent HTTP connections accepted by one connector listener.
const MAX_HTTP_CONNECTIONS: usize = 1024;

const HEADER_X_ACCEL_BUFFERING: HeaderName = HeaderName::from_static("x-accel-buffering");
const HEADER_LAST_EVENT_ID: HeaderName = HeaderName::from_static("last-event-id");
const HEADER_REFERRER_POLICY: HeaderName = HeaderName::from_static("referrer-policy");
const HEADER_CSP: HeaderName = HeaderName::from_static("content-security-policy");
const HEADER_X_FRAME_OPTIONS: HeaderName = HeaderName::from_static("x-frame-options");

const VERIFY_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'";

/// Immutable configuration and runtime handles shared across connections of one
/// website chat HTTP listener.
#[derive(Clone)]
pub struct HttpState {
    pub home: Home,
    pub company: ProjectSlug,
    pub connector: String,
    pub prefix: String,
    pub allowed_origins: BTreeSet<String>,
    pub render_policy: RenderPolicy,
    pub hub: Arc<WebsiteChatHub>,
    pub verification: Option<Arc<dyn VisitorVerification>>,
    pub inbox: Arc<dyn Inbox>,
    pub clock: Clock,
    pub keepalive_interval: Duration,
    pub widget_js: Bytes,
    pub widget_etag: String,
}

impl HttpState {
    /// Renders `WIDGET_JS` with this connector's allowed image origins
    /// (company `allowed_origins` plus connector origin) and computes an ETag
    /// over the exact served bytes.
    pub fn render_widget_bundle(policy: &RenderPolicy) -> (Bytes, String) {
        let origins: Vec<&str> = policy
            .allowed_image_origins()
            .iter()
            .map(String::as_str)
            .collect();
        let origins_json = serde_json::to_string(&origins).unwrap_or_else(|_| "[]".to_owned());
        let rendered =
            WIDGET_JS.replacen("/*__INSTRUKT_ALLOWED_IMAGE_ORIGINS__*/[]", &origins_json, 1);
        let bytes = Bytes::from(rendered);
        let etag = Self::compute_etag(bytes.as_ref());
        (bytes, etag)
    }

    pub fn compute_etag(bytes: &[u8]) -> String {
        let digest = Sha256::digest(bytes);
        format!("\"{}\"", hex::encode(&digest[..12]))
    }

    fn is_allowed_origin(&self, origin: &str) -> bool {
        self.allowed_origins.contains(origin)
    }
}

/// Runs the loopback HTTP/1.1 + SSE server on `listener` until `shutdown`
/// signals `true`.
pub async fn serve(
    listener: TcpListener,
    state: Arc<HttpState>,
    mut shutdown: watch::Receiver<bool>,
) {
    let conn_permits = Arc::new(tokio::sync::Semaphore::new(MAX_HTTP_CONNECTIONS));
    loop {
        tokio::select! {
            _ = shutdown.changed() => {
                if *shutdown.borrow() {
                    break;
                }
            }
            accepted = listener.accept() => {
                let (stream, _peer) = match accepted {
                    Ok(pair) => pair,
                    Err(err) => {
                        tracing::warn!(
                            event = "website_chat_accept_error",
                            connector = %state.connector,
                            error = %err,
                            "website chat listener accept failed"
                        );
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        continue;
                    }
                };
                let Ok(permit) = Arc::clone(&conn_permits).try_acquire_owned() else {
                    drop(stream);
                    continue;
                };
                let conn_state = Arc::clone(&state);
                let conn_shutdown = shutdown.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    let io = TokioIo::new(stream);
                    let service = service_fn(move |req| {
                        let req_state = Arc::clone(&conn_state);
                        let req_shutdown = conn_shutdown.clone();
                        async move {
                            Ok::<_, Infallible>(handle_request(req, req_state, req_shutdown).await)
                        }
                    });
                    let mut builder = http1::Builder::new();
                    builder
                        .timer(TokioTimer::new())
                        .header_read_timeout(HEADER_READ_TIMEOUT)
                        .keep_alive(true);
                    if let Err(err) = builder.serve_connection(io, service).await {
                        tracing::debug!(
                            event = "website_chat_connection_closed",
                            error = %err
                        );
                    }
                });
            }
        }
    }
}

/// Binds strictly on loopback `127.0.0.1:<port>` (never `0.0.0.0`).
pub async fn bind_loopback(port: u16) -> std::io::Result<TcpListener> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    TcpListener::bind(addr).await
}

type HttpResp = Response<BoxBody<Bytes, Infallible>>;

fn full_body(bytes: impl Into<Bytes>) -> BoxBody<Bytes, Infallible> {
    Full::new(bytes.into()).boxed()
}

fn empty_response(status: StatusCode) -> HttpResp {
    Response::builder()
        .status(status)
        .body(full_body(Bytes::new()))
        .unwrap_or_else(|_| Response::new(full_body(Bytes::new())))
}

fn json_response(status: StatusCode, body: &impl Serialize, origin: Option<&str>) -> HttpResp {
    let encoded = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    if let Some(origin) = origin {
        builder = add_cors_headers(builder, origin);
    }
    builder
        .body(full_body(encoded))
        .unwrap_or_else(|_| empty_response(StatusCode::INTERNAL_SERVER_ERROR))
}

fn add_cors_headers(builder: http::response::Builder, origin: &str) -> http::response::Builder {
    // Never emit Access-Control-Allow-Credentials: sessions use explicit
    // Authorization: Bearer headers with credentials: "omit".
    builder
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin)
        .header(header::VARY, "Origin")
}

fn extract_origin(req: &Request<HyperIncoming>) -> Option<&str> {
    let value = req.headers().get(header::ORIGIN)?.to_str().ok()?.trim();
    if value.is_empty() || value.eq_ignore_ascii_case("null") {
        return None;
    }
    Some(value)
}

fn extract_bearer_token(req: &Request<HyperIncoming>) -> Result<Option<&str>, ()> {
    let Some(raw) = req.headers().get(header::AUTHORIZATION) else {
        return Ok(None);
    };
    let text = raw.to_str().map_err(|_| ())?.trim();
    let token = text
        .strip_prefix("Bearer ")
        .or_else(|| text.strip_prefix("bearer "))
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or(())?;
    Ok(Some(token))
}

#[derive(Deserialize)]
struct PostMessageRequest {
    client_id: String,
    text: String,
}

#[derive(Serialize)]
struct PostMessageResponse {
    conversation_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    bearer_token: Option<String>,
    message: WireMessage,
}

#[derive(Serialize)]
struct ErrorBody<'a> {
    error: &'a str,
}

async fn handle_request(
    req: Request<HyperIncoming>,
    state: Arc<HttpState>,
    shutdown: watch::Receiver<bool>,
) -> HttpResp {
    let path = req.uri().path().to_owned();
    let Some(rest) = path.strip_prefix(&state.prefix) else {
        return empty_response(StatusCode::NOT_FOUND);
    };

    match (req.method(), rest) {
        (&Method::GET, "/widget.js") => handle_widget_js(&req, &state),
        (&Method::OPTIONS, "/messages" | "/stream") => handle_preflight(&req, &state),
        (&Method::POST, "/messages") => handle_post_message(req, state).await,
        (&Method::GET, "/stream") => handle_stream(req, state, shutdown).await,
        (&Method::GET, sub) if sub.starts_with("/verify/") => {
            let token = &sub["/verify/".len()..];
            handle_verify_get(&state, token)
        }
        (&Method::POST, sub) if sub.starts_with("/verify/") => {
            let token = sub["/verify/".len()..].to_owned();
            handle_verify_post(state, token).await
        }
        _ => empty_response(StatusCode::NOT_FOUND),
    }
}

fn handle_widget_js(req: &Request<HyperIncoming>, state: &HttpState) -> HttpResp {
    let allowed_origin = extract_origin(req).filter(|o| state.is_allowed_origin(o));
    if req
        .headers()
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|etag| etag.trim() == state.widget_etag)
    {
        let mut builder = Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::ETAG, &state.widget_etag)
            .header(
                header::CACHE_CONTROL,
                "public, max-age=300, stale-while-revalidate=60",
            )
            .header(header::VARY, "Origin");
        if let Some(origin) = allowed_origin {
            builder = builder.header(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
        }
        return builder
            .body(full_body(Bytes::new()))
            .unwrap_or_else(|_| empty_response(StatusCode::NOT_MODIFIED));
    }
    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(
            header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )
        .header(
            header::CACHE_CONTROL,
            "public, max-age=300, stale-while-revalidate=60",
        )
        .header(header::ETAG, &state.widget_etag)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::VARY, "Origin");
    if let Some(origin) = allowed_origin {
        builder = builder.header(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
    }
    builder
        .body(full_body(state.widget_js.clone()))
        .unwrap_or_else(|_| empty_response(StatusCode::INTERNAL_SERVER_ERROR))
}

fn handle_preflight(req: &Request<HyperIncoming>, state: &HttpState) -> HttpResp {
    let Some(origin) = extract_origin(req) else {
        return empty_response(StatusCode::FORBIDDEN);
    };
    if !state.is_allowed_origin(origin) {
        return empty_response(StatusCode::FORBIDDEN);
    }
    add_cors_headers(Response::builder().status(StatusCode::NO_CONTENT), origin)
        .header(header::ACCESS_CONTROL_ALLOW_METHODS, "GET, POST, OPTIONS")
        .header(
            header::ACCESS_CONTROL_ALLOW_HEADERS,
            "authorization, last-event-id, content-type",
        )
        .header(header::ACCESS_CONTROL_MAX_AGE, "600")
        .body(full_body(Bytes::new()))
        .unwrap_or_else(|_| empty_response(StatusCode::INTERNAL_SERVER_ERROR))
}

async fn handle_post_message(req: Request<HyperIncoming>, state: Arc<HttpState>) -> HttpResp {
    let Some(origin) = extract_origin(&req).map(str::to_owned) else {
        return empty_response(StatusCode::FORBIDDEN);
    };
    if !state.is_allowed_origin(&origin) {
        return empty_response(StatusCode::FORBIDDEN);
    }
    let bearer = match extract_bearer_token(&req) {
        Ok(opt) => opt.map(str::to_owned),
        Err(()) => {
            return json_response(
                StatusCode::UNAUTHORIZED,
                &ErrorBody {
                    error: "invalid authorization header",
                },
                Some(&origin),
            );
        }
    };

    let limited = Limited::new(req.into_body(), MAX_MESSAGE_BODY_BYTES);
    let body_bytes = match limited.collect().await {
        Ok(collected) => collected.to_bytes(),
        Err(_) => {
            return json_response(
                StatusCode::PAYLOAD_TOO_LARGE,
                &ErrorBody {
                    error: "request body exceeds size limit",
                },
                Some(&origin),
            );
        }
    };

    let payload: PostMessageRequest = match serde_json::from_slice(&body_bytes) {
        Ok(parsed) => parsed,
        Err(_) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                &ErrorBody {
                    error: "malformed JSON message payload",
                },
                Some(&origin),
            );
        }
    };

    let client_id = payload.client_id.trim();
    if client_id.is_empty()
        || client_id.chars().count() > MAX_CLIENT_ID_CHARS
        || !client_id
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b.is_ascii_whitespace())
    {
        return json_response(
            StatusCode::BAD_REQUEST,
            &ErrorBody {
                error: "invalid client_id",
            },
            Some(&origin),
        );
    }
    let text = payload.text.trim();
    if text.is_empty() || text.chars().count() > MAX_MESSAGE_TEXT_CHARS {
        return json_response(
            StatusCode::BAD_REQUEST,
            &ErrorBody {
                error: "message text must be non-empty and within length limit",
            },
            Some(&origin),
        );
    }

    let now = (state.clock)();
    let client_id_owned = client_id.to_owned();
    let text_owned = text.to_owned();
    let origin_owned = origin.clone();

    let db_outcome = if let Some(raw_token) = bearer {
        let state_bg = Arc::clone(&state);
        tokio::task::spawn_blocking(move || {
            let Some(conv) = _store::authenticate_token(
                &state_bg.home,
                state_bg.company.as_str(),
                &state_bg.connector,
                &raw_token,
            )?
            else {
                return Ok(None);
            };
            if conv.origin != origin_owned {
                return Ok(None);
            }
            let (msg, inserted) = _store::append_visitor_message(
                &state_bg.home,
                &conv.id,
                &client_id_owned,
                &text_owned,
                now,
            )?;
            Ok::<_, _store::WebsiteStoreError>(Some((conv, None, msg, inserted)))
        })
        .await
    } else {
        let state_bg = Arc::clone(&state);
        tokio::task::spawn_blocking(move || {
            let (created, msg) = _store::create_session_with_message(
                &state_bg.home,
                state_bg.company.as_str(),
                &state_bg.connector,
                &origin_owned,
                &client_id_owned,
                &text_owned,
                now,
            )?;
            Ok::<_, _store::WebsiteStoreError>(Some((
                created.conversation,
                Some(created.bearer_token),
                msg,
                true,
            )))
        })
        .await
    };

    let (conv, new_token, msg, inserted) = match db_outcome {
        Ok(Ok(Some(tuple))) => tuple,
        Ok(Ok(None)) => {
            return json_response(
                StatusCode::UNAUTHORIZED,
                &ErrorBody {
                    error: "invalid or expired session token",
                },
                Some(&origin),
            );
        }
        Ok(Err(err)) => {
            tracing::warn!(
                event = "website_chat_store_error",
                connector = %state.connector,
                error = %err
            );
            return json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                &ErrorBody {
                    error: "could not persist message",
                },
                Some(&origin),
            );
        }
        Err(_) => {
            return json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                &ErrorBody {
                    error: "internal worker error",
                },
                Some(&origin),
            );
        }
    };

    if inserted {
        // Publish non-secret conversation coordinates onto INSTRUKT_CONVERSATIONS.
        // The bearer token never leaves the browser/token_hash boundary.
        let incoming = Incoming {
            connector: state.connector.clone(),
            conversation: conv.id.clone(),
            message: format!("m:{}", msg.seq),
            sender: format!("visitor:{}", conv.id),
            sender_display: None,
            written_at: msg.created_at,
            text: msg.body.clone(),
            is_direct: true,
            thread: None,
            attachments: Vec::new(),
            registration: None,
            reply_reference: None,
            edit: None,
            channel: None,
        };
        let inbox = Arc::clone(&state.inbox);
        let retain_result = tokio::task::spawn_blocking(move || inbox.retain(incoming)).await;
        match retain_result {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                state.inbox.unretained(&err.cause);
                return json_response(
                    StatusCode::SERVICE_UNAVAILABLE,
                    &ErrorBody {
                        error: "conversation intake temporarily unavailable",
                    },
                    Some(&origin),
                );
            }
            Err(_) => {
                return json_response(
                    StatusCode::SERVICE_UNAVAILABLE,
                    &ErrorBody {
                        error: "conversation intake worker unavailable",
                    },
                    Some(&origin),
                );
            }
        }
    }

    let wire = WireMessage::from_stored(&msg, &state.render_policy);
    if inserted {
        state
            .hub
            .publish_message(&conv.id, SseFrame::Message(wire.clone()));
    }

    let status = if new_token.is_some() {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    json_response(
        status,
        &PostMessageResponse {
            conversation_id: conv.id,
            bearer_token: new_token,
            message: wire,
        },
        Some(&origin),
    )
}

async fn handle_stream(
    req: Request<HyperIncoming>,
    state: Arc<HttpState>,
    mut shutdown: watch::Receiver<bool>,
) -> HttpResp {
    let Some(origin) = extract_origin(&req).map(str::to_owned) else {
        return empty_response(StatusCode::FORBIDDEN);
    };
    if !state.is_allowed_origin(&origin) {
        return empty_response(StatusCode::FORBIDDEN);
    }
    // Reject query-string bearer tokens explicitly so credentials never enter
    // URLs, Cloudflare access logs, or referrers.
    if req
        .uri()
        .query()
        .is_some_and(|q| q.split('&').any(|pair| pair.starts_with("token=")))
    {
        return json_response(
            StatusCode::BAD_REQUEST,
            &ErrorBody {
                error: "bearer tokens must be sent in the Authorization header, never in the URL",
            },
            Some(&origin),
        );
    }

    let raw_token = match extract_bearer_token(&req) {
        Ok(Some(token)) => token.to_owned(),
        Ok(None) | Err(()) => {
            return json_response(
                StatusCode::UNAUTHORIZED,
                &ErrorBody {
                    error: "missing or invalid Authorization bearer token",
                },
                Some(&origin),
            );
        }
    };

    let last_event_id: i64 = match req.headers().get(&HEADER_LAST_EVENT_ID) {
        None => 0,
        Some(value) => match value
            .to_str()
            .ok()
            .and_then(|s| s.trim().parse::<i64>().ok())
        {
            Some(n) if n >= 0 => n,
            _ => {
                return json_response(
                    StatusCode::BAD_REQUEST,
                    &ErrorBody {
                        error: "invalid Last-Event-ID header",
                    },
                    Some(&origin),
                );
            }
        },
    };

    let now = (state.clock)();
    let origin_check = origin.clone();
    let state_auth = Arc::clone(&state);
    let auth_result = tokio::task::spawn_blocking(move || {
        let Some(conv) = _store::authenticate_token(
            &state_auth.home,
            state_auth.company.as_str(),
            &state_auth.connector,
            &raw_token,
        )?
        else {
            return Ok(None);
        };
        if conv.origin != origin_check {
            return Ok(None);
        }
        let _ =
            _store::touch_last_seen_if_stale(&state_auth.home, &conv.id, conv.last_seen_at, now);
        Ok::<_, _store::WebsiteStoreError>(Some(conv))
    })
    .await;

    let conv = match auth_result {
        Ok(Ok(Some(conv))) => conv,
        Ok(Ok(None)) => {
            return json_response(
                StatusCode::UNAUTHORIZED,
                &ErrorBody {
                    error: "invalid or expired session token",
                },
                Some(&origin),
            );
        }
        _ => {
            return json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                &ErrorBody {
                    error: "could not authenticate stream",
                },
                Some(&origin),
            );
        }
    };

    // Subscribe BEFORE querying catch-up messages so no frame committed
    // between query and subscribe is missed.
    let mut subscription = match state.hub.subscribe(&conv.id) {
        Ok(sub) => sub,
        Err(HubFull::PerConversationLimit | HubFull::GlobalLimit) => {
            let mut resp = json_response(
                StatusCode::TOO_MANY_REQUESTS,
                &ErrorBody {
                    error: "too many concurrent streams",
                },
                Some(&origin),
            );
            resp.headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("5"));
            return resp;
        }
    };

    let conv_id = conv.id.clone();
    let state_hist = Arc::clone(&state);
    let catchup = match tokio::task::spawn_blocking(move || {
        _store::messages_after(
            &state_hist.home,
            &conv_id,
            last_event_id,
            HISTORY_REPLAY_LIMIT,
        )
    })
    .await
    {
        Ok(Ok(rows)) => rows,
        _ => {
            return json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                &ErrorBody {
                    error: "could not load conversation history",
                },
                Some(&origin),
            );
        }
    };

    let (tx, rx) = mpsc::channel::<Result<Frame<Bytes>, Infallible>>(32);
    let keepalive_interval = state.keepalive_interval;
    let render_policy = state.render_policy.clone();

    tokio::spawn(async move {
        if tx
            .send(Ok(Frame::data(Bytes::from_static(b"retry: 3000\n\n"))))
            .await
            .is_err()
        {
            return;
        }

        let mut last_sent_seq = last_event_id;
        for row in catchup {
            if row.seq <= last_sent_seq {
                continue;
            }
            let frame = SseFrame::Message(WireMessage::from_stored(&row, &render_policy));
            if let Ok(encoded) = frame.encode_sse() {
                if tx
                    .send(Ok(Frame::data(Bytes::from(encoded))))
                    .await
                    .is_err()
                {
                    return;
                }
                last_sent_seq = row.seq;
            }
        }

        let mut ticker = tokio::time::interval(keepalive_interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // Consume the immediate first tick so the first keepalive fires after `keepalive_interval`.
        ticker.tick().await;

        loop {
            tokio::select! {
                biased;
                _ = tx.closed() => {
                    break;
                }
                _ = shutdown.changed() => {
                    if *shutdown.borrow() {
                        break;
                    }
                }
                _ = ticker.tick() => {
                    if tx.send(Ok(Frame::data(Bytes::from_static(b": ka\n\n")))).await.is_err() {
                        break;
                    }
                }
                maybe_frame = subscription.rx.recv() => {
                    let Some(frame) = maybe_frame else {
                        break;
                    };
                    if let Some(seq) = frame.seq() {
                        if seq <= last_sent_seq {
                            continue;
                        }
                        last_sent_seq = seq;
                    }
                    if let Ok(encoded) = frame.encode_sse()
                        && tx.send(Ok(Frame::data(Bytes::from(encoded)))).await.is_err()
                    {
                        break;
                    }
                }
            }
        }
    });

    let body_stream = stream::unfold(rx, |mut rx| async move {
        let item = rx.recv().await?;
        Some((item, rx))
    });
    let body = StreamBody::new(body_stream).boxed();

    add_cors_headers(Response::builder().status(StatusCode::OK), &origin)
        .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-cache, no-transform")
        .header(HEADER_X_ACCEL_BUFFERING, "no")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(body)
        .unwrap_or_else(|_| empty_response(StatusCode::INTERNAL_SERVER_ERROR))
}

fn valid_verify_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 256
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn html_response(status: StatusCode, body: String) -> HttpResp {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .header(HEADER_REFERRER_POLICY, "no-referrer")
        .header(HEADER_CSP, VERIFY_CSP)
        .header(HEADER_X_FRAME_OPTIONS, "DENY")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(full_body(body))
        .unwrap_or_else(|_| empty_response(StatusCode::INTERNAL_SERVER_ERROR))
}

/// Renders a static confirmation form on `GET /verify/<token>`. Never mutates
/// state or invokes the email-wall verifier so email link scanners (SafeLinks)
/// cannot consume single-use tokens.
fn handle_verify_get(state: &HttpState, token: &str) -> HttpResp {
    if !valid_verify_token(token) {
        return html_response(
            StatusCode::BAD_REQUEST,
            render_verify_status_page(
                "Invalid verification link",
                "This verification link is invalid or malformed.",
            ),
        );
    }
    let action = format!("{}/verify/{token}", state.prefix);
    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>Confirm email verification</title>\
         <style>body{{font-family:system-ui,-apple-system,sans-serif;max-width:460px;margin:64px auto;padding:0 20px;line-height:1.5;color:#14161a}}\
         button{{background:#1f2937;color:#fff;border:none;border-radius:8px;padding:12px 20px;font-size:15px;font-weight:600;cursor:pointer}}</style>\
         </head><body><h1>Confirm your email</h1>\
         <p>Click the button below to verify your email address and continue your chat.</p>\
         <form method=\"POST\" action=\"{action}\"><button type=\"submit\">Verify email address</button></form>\
         </body></html>"
    );
    html_response(StatusCode::OK, html)
}

/// Delegates `POST /verify/<token>` to the active email-wall verifier, failing
/// closed when inactive or rejected, and on acceptance appends the verified
/// transcript notice + `company.website_chat.visitor_verified` handoff event
/// and pushes a live SSE update to open tabs.
async fn handle_verify_post(state: Arc<HttpState>, token: String) -> HttpResp {
    if !valid_verify_token(&token) {
        return html_response(
            StatusCode::BAD_REQUEST,
            render_verify_status_page(
                "Verification failed",
                "This verification link is invalid, expired, or has already been used.",
            ),
        );
    }
    let Some(verifier) = state.verification.as_ref() else {
        tracing::info!(
            event = "website_chat_verify_inactive",
            company = %state.company,
            connector = %state.connector,
            route = "/verify/<redacted>",
            "email verification request refused because no email-wall contract is active"
        );
        return html_response(
            StatusCode::SERVICE_UNAVAILABLE,
            render_verify_status_page(
                "Verification unavailable",
                "Email verification is not currently available.",
            ),
        );
    };

    let verified = match verifier
        .verify(state.company.as_str(), &state.connector, &token)
        .await
    {
        Ok(conv) => conv,
        Err(VerifyRefused::InvalidOrExpired) => {
            return html_response(
                StatusCode::BAD_REQUEST,
                render_verify_status_page(
                    "Verification failed",
                    "This verification link is invalid, expired, or has already been used.",
                ),
            );
        }
        Err(VerifyRefused::Unavailable) => {
            return html_response(
                StatusCode::SERVICE_UNAVAILABLE,
                render_verify_status_page(
                    "Verification unavailable",
                    "Email verification is temporarily unavailable. Please try again shortly.",
                ),
            );
        }
    };

    let now = (state.clock)();
    let state_bg = Arc::clone(&state);
    let conversation_id = verified.conversation.clone();
    let recorded = tokio::task::spawn_blocking(move || {
        let (msg, inserted) = _store::append_verified_notice_and_event(
            &state_bg.home,
            &state_bg.company,
            &state_bg.connector,
            &conversation_id,
            None,
            _store::VERIFIED_NOTICE_TEXT,
            now,
        )?;
        if inserted {
            instrukt_runner::transport::announce(&state_bg.home, now);
        }
        Ok::<_, _store::WebsiteStoreError>(msg)
    })
    .await;

    let msg = match recorded {
        Ok(Ok(msg)) => msg,
        Ok(Err(_store::WebsiteStoreError::UnknownConversation(_))) => {
            return html_response(
                StatusCode::BAD_REQUEST,
                render_verify_status_page(
                    "Verification failed",
                    "This verification link is invalid, expired, or has already been used.",
                ),
            );
        }
        _ => {
            return html_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                render_verify_status_page(
                    "Verification error",
                    "Could not complete verification. Please try again shortly.",
                ),
            );
        }
    };

    state.hub.publish_message(
        &verified.conversation,
        SseFrame::Verified(WireVerified {
            seq: msg.seq,
            text: msg.body,
            created_at: msg.created_at.to_string(),
        }),
    );

    html_response(
        StatusCode::OK,
        render_verify_status_page(
            "Email verified",
            "Your email address is verified. You can return to your open chat window — it updates automatically.",
        ),
    )
}

fn render_verify_status_page(title: &str, message: &str) -> String {
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{title}</title>\
         <style>body{{font-family:system-ui,-apple-system,sans-serif;max-width:460px;margin:64px auto;padding:0 20px;line-height:1.5;color:#14161a}}</style>\
         </head><body><h1>{title}</h1><p>{message}</p></body></html>"
    )
}

/// Default SSE keepalive interval re-exported for tests and configuration.
pub const DEFAULT_KEEPALIVE: Duration = SSE_KEEPALIVE_INTERVAL;
