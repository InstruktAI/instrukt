//! Bounded asynchronous intake for `POST /hooks/inbound/feedback`
//! (`project/instrukt/spec/feature/runner/product-feedback`).
//!
//! Shares [`BoundedAdmission`] with conversation ingress under an independent
//! concurrency and drain budget so feedback traffic never stalls sign-in
//! returns, webhook probes, or other routes. Stores nothing locally and invokes
//! no model on ingress; acceptance ends strictly at cluster JetStream `PubAck`.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use http::Method;
use instrukt_core::config::{
    Configuration, FeedbackAdmission, FeedbackReceiverConfig, SecretValue,
    inspect_global_feedback_receiver,
};
use instrukt_core::home::Home;
use subtle::ConstantTimeEq as _;
use tokio::sync::watch;

use super::_admission::{AdmissionRefusal, BoundedAdmission};
use super::_http::{BodyRefusal, Reply, Request};
use crate::feedback::{
    FEEDBACK_HTTP_PATH, FEEDBACK_METHOD_NOT_ALLOWED_BODY, FeedbackSubmission,
    MAX_FEEDBACK_WIRE_BYTES, publish_feedback_within,
};
use crate::transport::NatsClient;

/// Independent concurrency ceiling for `/hooks/inbound/feedback`.
const MAX_CONCURRENT_FEEDBACK_REQUESTS: usize = 16;

/// Monotonic per-request deadline and shutdown drain bound.
const FEEDBACK_INGRESS_DEADLINE: Duration = Duration::from_secs(10);

/// Maximum HTTP header count accepted on `/hooks/inbound/feedback`.
const MAX_FEEDBACK_HEADERS: usize = 32;

/// Maximum individual HTTP header value byte length accepted on `/hooks/inbound/feedback`.
const MAX_FEEDBACK_HEADER_VALUE_BYTES: usize = 4 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FeedbackHttpResponse {
    Accepted,
    InvalidPayload,
    Unauthorized,
    NotFound,
    MethodNotAllowed,
    PayloadTooLarge,
    UnsupportedMediaType,
    Unavailable,
}

impl FeedbackHttpResponse {
    fn status_and_body(self) -> (u16, &'static str) {
        match self {
            Self::Accepted => (202, "accepted\n"),
            Self::InvalidPayload => (400, "invalid feedback payload\n"),
            Self::Unauthorized => (401, "unauthorized\n"),
            Self::NotFound => (404, "not found\n"),
            Self::MethodNotAllowed => (405, FEEDBACK_METHOD_NOT_ALLOWED_BODY),
            Self::PayloadTooLarge => (413, "payload too large\n"),
            Self::UnsupportedMediaType => (415, "application/json required\n"),
            Self::Unavailable => (503, "feedback intake unavailable\n"),
        }
    }

    fn reason(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::InvalidPayload => "invalid_payload",
            Self::Unauthorized => "unauthorized",
            Self::NotFound => "not_found",
            Self::MethodNotAllowed => "method_not_allowed",
            Self::PayloadTooLarge => "payload_too_large",
            Self::UnsupportedMediaType => "unsupported_media_type",
            Self::Unavailable => "unavailable",
        }
    }

    fn reject(self, request: Request) {
        let (status, _) = self.status_and_body();
        if self == Self::Unauthorized {
            tracing::warn!(
                event = "feedback_ingress_rejected",
                status,
                reason = self.reason(),
            );
        } else {
            tracing::debug!(
                event = "feedback_ingress_rejected",
                status,
                reason = self.reason(),
            );
        }
        self.respond(request);
    }

    fn respond(self, request: Request) {
        let (status, body) = self.status_and_body();
        request.respond(
            Reply::plain(status, body),
            "feedback_ingress_response_failed",
        );
    }
}

struct CachedClusterClient {
    cluster_url: String,
    seed: String,
    client: NatsClient,
}

/// Independent bounded supervisor for `/hooks/inbound/feedback`.
pub(super) struct FeedbackIngressSupervisor {
    home: Home,
    admission: BoundedAdmission,
    cluster_cache: Arc<Mutex<Option<CachedClusterClient>>>,
    deadline: Duration,
}

impl FeedbackIngressSupervisor {
    pub(super) fn new(home: Home) -> Self {
        Self {
            home,
            admission: BoundedAdmission::new(
                "feedback",
                MAX_CONCURRENT_FEEDBACK_REQUESTS,
                FEEDBACK_INGRESS_DEADLINE,
            ),
            cluster_cache: Arc::new(Mutex::new(None)),
            deadline: FEEDBACK_INGRESS_DEADLINE,
        }
    }

    /// Returns true when `url` matches the exact `/hooks/inbound/feedback` path
    /// (allowing an optional query string, never a trailing slash or suffix).
    pub(super) fn matches_path(url: &str) -> bool {
        url.split('?').next() == Some(FEEDBACK_HTTP_PATH)
    }

    /// Dispatches one `/hooks/inbound/feedback` request into a bounded task.
    pub(super) fn dispatch(&self, request: Request) {
        let ticket = match self.admission.admit() {
            Ok(ticket) => ticket,
            Err(refusal) => {
                let reason = match refusal {
                    AdmissionRefusal::ShuttingDown => "shutting_down",
                    AdmissionRefusal::Overloaded => "overloaded",
                };
                tracing::warn!(event = "feedback_ingress_unavailable", reason);
                FeedbackHttpResponse::Unavailable.respond(request);
                return;
            }
        };
        let job = FeedbackJob {
            home: self.home.clone(),
            cluster_cache: Arc::clone(&self.cluster_cache),
            shutdown: ticket.shutdown_receiver(),
            budget: self.deadline,
        };
        ticket.spawn(async move {
            handle_request(request, job).await;
        });
    }

    pub(super) async fn shutdown_and_drain(&self) {
        self.admission.shutdown_and_drain().await;
    }
}

struct FeedbackJob {
    home: Home,
    cluster_cache: Arc<Mutex<Option<CachedClusterClient>>>,
    shutdown: watch::Receiver<bool>,
    budget: Duration,
}

async fn handle_request(mut request: Request, job: FeedbackJob) {
    let FeedbackJob {
        home,
        cluster_cache,
        mut shutdown,
        budget,
    } = job;
    let deadline = Instant::now() + budget;

    // 1. Re-inspect global feedback receiver admission fresh on every request so
    //    opt-out, placement withdrawal, or secret rotation takes effect immediately
    //    without affecting independent routes.
    let admission = tokio::task::spawn_blocking({
        let home = home.clone();
        move || inspect_global_feedback_receiver(&home)
    })
    .await;
    let config: FeedbackReceiverConfig = match admission {
        Ok(Ok(FeedbackAdmission::Disabled)) => {
            FeedbackHttpResponse::NotFound.reject(request);
            return;
        }
        Ok(Ok(FeedbackAdmission::Admitted(cfg))) => *cfg,
        Ok(Ok(FeedbackAdmission::Withheld(_))) => {
            tracing::warn!(event = "feedback_ingress_withheld");
            FeedbackHttpResponse::Unavailable.respond(request);
            return;
        }
        Ok(Err(error)) => {
            tracing::warn!(event = "feedback_ingress_config_unreadable", %error);
            FeedbackHttpResponse::Unavailable.respond(request);
            return;
        }
        Err(error) => {
            tracing::warn!(event = "feedback_ingress_config_task_failed", %error);
            FeedbackHttpResponse::Unavailable.respond(request);
            return;
        }
    };

    // 2. Validate method, headers, media type, optional constant-time bearer,
    //    and declared Content-Length before allocating a body buffer.
    let headers: Vec<(&str, &str)> = request.headers().collect();
    if let Err(response) = validate_http_head(
        request.method(),
        &headers,
        request.body_length(),
        config.secret(),
    ) {
        response.reject(request);
        return;
    }

    // 3. Stream the bounded body, stopping immediately past
    //    `MAX_FEEDBACK_WIRE_BYTES` even for chunked requests with no Content-Length.
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() || *shutdown.borrow() {
        tracing::warn!(
            event = "feedback_ingress_unavailable",
            reason = "deadline_or_shutdown",
        );
        FeedbackHttpResponse::Unavailable.respond(request);
        return;
    }
    let read = tokio::select! {
        biased;
        _ = shutdown.wait_for(|stop| *stop) => {
            tracing::warn!(event = "feedback_ingress_body_read_cancelled");
            FeedbackHttpResponse::Unavailable.respond(request);
            return;
        }
        read = request.read_body(MAX_FEEDBACK_WIRE_BYTES, remaining) => read,
    };
    let body = match read {
        Ok(body) => body,
        Err(BodyRefusal::TooLarge) => {
            FeedbackHttpResponse::PayloadTooLarge.reject(request);
            return;
        }
        Err(BodyRefusal::Unreadable) => {
            FeedbackHttpResponse::InvalidPayload.reject(request);
            return;
        }
        Err(BodyRefusal::TimedOut) => {
            tracing::warn!(event = "feedback_ingress_body_read_timed_out");
            FeedbackHttpResponse::Unavailable.respond(request);
            return;
        }
    };

    // 4. Strictly validate JSON envelope and re-encode canonical minimal bytes.
    let canonical = match FeedbackSubmission::decode_strict(&body)
        .and_then(|submission| submission.to_wire_bytes())
    {
        Ok(bytes) => bytes,
        Err(_) => {
            FeedbackHttpResponse::InvalidPayload.reject(request);
            return;
        }
    };

    // 5. Publish directly to the TLS-first cluster stream with a fresh
    //    server-generated opaque id and zero forwarded headers.
    let seed = match tokio::task::spawn_blocking({
        let home = home.clone();
        move || Configuration::load_global(&home).and_then(|cfg| cfg.nats_seed())
    })
    .await
    {
        Ok(Ok(seed)) => seed,
        Ok(Err(error)) => {
            tracing::warn!(event = "feedback_ingress_seed_unavailable", %error);
            FeedbackHttpResponse::Unavailable.respond(request);
            return;
        }
        Err(error) => {
            tracing::warn!(event = "feedback_ingress_seed_task_failed", %error);
            FeedbackHttpResponse::Unavailable.respond(request);
            return;
        }
    };

    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() || *shutdown.borrow() {
        tracing::warn!(
            event = "feedback_ingress_unavailable",
            reason = "deadline_or_shutdown",
        );
        FeedbackHttpResponse::Unavailable.respond(request);
        return;
    }
    let client = match cluster_client(&cluster_cache, config.cluster(), &seed, remaining).await {
        Ok(client) => client,
        Err(error) => {
            tracing::warn!(event = "feedback_ingress_cluster_connect_failed", %error);
            FeedbackHttpResponse::Unavailable.respond(request);
            return;
        }
    };

    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() || *shutdown.borrow() {
        tracing::warn!(
            event = "feedback_ingress_unavailable",
            reason = "deadline_or_shutdown",
        );
        FeedbackHttpResponse::Unavailable.respond(request);
        return;
    }
    let publish = tokio::select! {
        biased;
        _ = shutdown.wait_for(|stop| *stop) => {
            tracing::warn!(
                event = "feedback_ingress_unavailable",
                reason = "shutting_down",
            );
            FeedbackHttpResponse::Unavailable.respond(request);
            return;
        }
        res = publish_feedback_within(&client, canonical, remaining) => res,
    };
    match publish {
        Ok(ack) => {
            tracing::info!(event = "feedback_ingress_accepted", sequence = ack.sequence,);
            FeedbackHttpResponse::Accepted.respond(request);
        }
        Err(error) => {
            tracing::warn!(event = "feedback_ingress_publish_failed", %error);
            // Evict cached client on transport errors so a restarted cluster
            // reconnects cleanly on the next request.
            if error.refusal().is_none() {
                let mut guard = cluster_cache.lock().unwrap_or_else(PoisonError::into_inner);
                *guard = None;
            }
            FeedbackHttpResponse::Unavailable.respond(request);
        }
    }
}

async fn cluster_client(
    cache: &Mutex<Option<CachedClusterClient>>,
    cluster: &instrukt_core::config::NatsClusterEndpoint,
    seed: &str,
    timeout: Duration,
) -> Result<NatsClient, crate::transport::NatsError> {
    {
        let guard = cache.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(existing) = guard.as_ref()
            && existing.cluster_url == cluster.url()
            && existing.seed == seed
            && existing.client.core_client().connection_state()
                != async_nats::connection::State::Disconnected
        {
            return Ok(existing.client.clone());
        }
    }
    let client = NatsClient::connect_cluster_tls_within(cluster, seed, timeout).await?;
    let mut guard = cache.lock().unwrap_or_else(PoisonError::into_inner);
    *guard = Some(CachedClusterClient {
        cluster_url: cluster.url().to_owned(),
        seed: seed.to_owned(),
        client: client.clone(),
    });
    Ok(client)
}

fn validate_http_head(
    method: &Method,
    headers: &[(&str, &str)],
    body_length: Option<usize>,
    expected_secret: Option<&SecretValue>,
) -> Result<(), FeedbackHttpResponse> {
    if *method != Method::POST {
        return Err(FeedbackHttpResponse::MethodNotAllowed);
    }
    if headers.len() > MAX_FEEDBACK_HEADERS {
        return Err(FeedbackHttpResponse::InvalidPayload);
    }

    let mut content_type: Option<&str> = None;
    let mut authorization: Option<&str> = None;
    for &(name, value) in headers {
        if value.len() > MAX_FEEDBACK_HEADER_VALUE_BYTES {
            return Err(FeedbackHttpResponse::InvalidPayload);
        }
        if name.eq_ignore_ascii_case("content-type") {
            if content_type.is_some() {
                return Err(FeedbackHttpResponse::UnsupportedMediaType);
            }
            content_type = Some(value);
        } else if name.eq_ignore_ascii_case("authorization") {
            if authorization.is_some() {
                return Err(FeedbackHttpResponse::Unauthorized);
            }
            authorization = Some(value);
        }
    }

    let is_json = content_type.is_some_and(is_json_content_type);
    if !is_json {
        return Err(FeedbackHttpResponse::UnsupportedMediaType);
    }

    if let Some(expected) = expected_secret {
        let Some(raw) = authorization else {
            return Err(FeedbackHttpResponse::Unauthorized);
        };
        let Some(token) = raw.strip_prefix("Bearer ") else {
            return Err(FeedbackHttpResponse::Unauthorized);
        };
        if token.is_empty() || !bool::from(token.as_bytes().ct_eq(expected.expose().as_bytes())) {
            return Err(FeedbackHttpResponse::Unauthorized);
        }
    }

    if body_length.is_some_and(|len| len > MAX_FEEDBACK_WIRE_BYTES) {
        return Err(FeedbackHttpResponse::PayloadTooLarge);
    }
    Ok(())
}

fn is_json_content_type(raw: &str) -> bool {
    let mut parts = raw.split(';');
    let Some(essence) = parts.next() else {
        return false;
    };
    if !essence.trim().eq_ignore_ascii_case("application/json") {
        return false;
    }
    for param in parts {
        let trimmed = param.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            return false;
        };
        if !k.trim().eq_ignore_ascii_case("charset") {
            return false;
        }
        let charset = v.trim().trim_matches('"');
        if !charset.eq_ignore_ascii_case("utf-8") {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_missing_or_wrong_media_type() {
        assert_eq!(
            validate_http_head(&Method::POST, &[], Some(20), None),
            Err(FeedbackHttpResponse::UnsupportedMediaType)
        );
        assert_eq!(
            validate_http_head(
                &Method::POST,
                &[("Content-Type", "text/plain")],
                Some(20),
                None
            ),
            Err(FeedbackHttpResponse::UnsupportedMediaType)
        );
        assert_eq!(
            validate_http_head(
                &Method::POST,
                &[("Content-Type", "application/json; charset=latin1")],
                Some(20),
                None,
            ),
            Err(FeedbackHttpResponse::UnsupportedMediaType)
        );
    }

    #[test]
    fn rejects_duplicate_content_type() {
        assert_eq!(
            validate_http_head(
                &Method::POST,
                &[
                    ("Content-Type", "application/json"),
                    ("Content-Type", "application/json"),
                ],
                Some(20),
                None,
            ),
            Err(FeedbackHttpResponse::UnsupportedMediaType)
        );
    }

    #[test]
    fn accepts_utf8_json_content_type() {
        assert_eq!(
            validate_http_head(
                &Method::POST,
                &[("Content-Type", "application/json; charset=utf-8")],
                Some(20),
                None,
            ),
            Ok(())
        );
    }

    #[test]
    fn rejects_duplicate_or_non_bearer_authorization() {
        let expected = SecretValue::new("secret-token".into());
        assert_eq!(
            validate_http_head(
                &Method::POST,
                &[
                    ("Content-Type", "application/json"),
                    ("Authorization", "Bearer secret-token"),
                    ("Authorization", "Bearer other"),
                ],
                Some(20),
                Some(&expected),
            ),
            Err(FeedbackHttpResponse::Unauthorized)
        );
        assert_eq!(
            validate_http_head(
                &Method::POST,
                &[
                    ("Content-Type", "application/json"),
                    ("Authorization", "Basic c2VjcmV0"),
                ],
                Some(20),
                Some(&expected),
            ),
            Err(FeedbackHttpResponse::Unauthorized)
        );
    }

    #[test]
    fn accepts_exact_single_bearer_token() {
        let expected = SecretValue::new("secret-token".into());
        assert_eq!(
            validate_http_head(
                &Method::POST,
                &[
                    ("Content-Type", "application/json"),
                    ("Authorization", "Bearer secret-token"),
                ],
                Some(20),
                Some(&expected),
            ),
            Ok(())
        );
    }
}
