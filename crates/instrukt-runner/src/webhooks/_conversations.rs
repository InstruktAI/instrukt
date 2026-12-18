//! Bounded asynchronous intake for `POST /hooks/inbound/conversations/<route>`.
//!
//! Dispatches off `webhooks.rs`'s serial HTTP accept loop into bounded,
//! supervised Tokio tasks with immediate 503 overload refusal, monotonic
//! deadline budgeting, local JetStream PubAck or reciprocal-XKey remote Core
//! NATS relay, drained shutdown, and post-reply outside-call meter handover.

use std::io::Read as _;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use instrukt_core::config::{
    CONVERSATION_INGRESS_DEADLINE, CONVERSATION_INGRESS_MAX_BODY_BYTES,
    CONVERSATION_INGRESS_MAX_HEADER_VALUE_BYTES, CONVERSATION_INGRESS_MAX_HEADERS, Configuration,
    ConversationRoute, NatsSettings, SecretSource, is_valid_route_token, resolve_secret_from,
};
use instrukt_core::home::Home;
use instrukt_outside::CallMeter;
use jiff::Timestamp;
use tiny_http::{Method, Request, Response};
use tokio::sync::watch;

use super::_admission::{AdmissionRefusal, BoundedAdmission};

use crate::interfaces::{
    ConversationIngressRequest, ConversationIntake, ConversationIntakeError,
    ConversationVerifyOutcome,
};
use crate::transport::NatsEndpoints;
use crate::transport::conversation_relay::{
    IngressRelayKeys, RelayError, publish_local_conversation_within, send_remote_submission,
};

/// Exact reserved path prefix for push conversation webhooks.
pub(super) const CONVERSATION_INGRESS_PREFIX: &str = "/hooks/inbound/conversations/";

/// Maximum concurrent in-flight conversation ingress requests before immediate
/// HTTP 503 overload refusal.
const MAX_CONCURRENT_CONVERSATION_REQUESTS: usize = 32;

/// Closed wire response vocabulary for push conversation HTTP intake.
/// Public responses stay generic while internal diagnostics are logged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IngressResponse {
    Accepted,
    Ignored,
    MalformedRequest,
    TooManyHeaders,
    HeaderTooLarge,
    DuplicateContentType,
    UnreadableBody,
    Unauthorized,
    NotFound,
    MethodNotAllowed,
    PayloadTooLarge,
    UnsupportedMediaType,
    ShuttingDown,
    Overloaded,
    RuntimeUnavailable,
    TimedOut,
    RouteResolutionFailed,
    TemporarilyUnavailable,
}

impl IngressResponse {
    fn status_and_body(self) -> (u16, &'static str) {
        match self {
            Self::Accepted => (200, "accepted\n"),
            Self::Ignored => (200, "ignored\n"),
            Self::MalformedRequest => (400, "malformed request\n"),
            Self::TooManyHeaders => (400, "too many headers\n"),
            Self::HeaderTooLarge => (400, "header too large\n"),
            Self::DuplicateContentType => (400, "duplicate content-type\n"),
            Self::UnreadableBody => (400, "unreadable body\n"),
            Self::Unauthorized => (401, "unauthorized\n"),
            Self::NotFound => (404, "route not found\n"),
            Self::MethodNotAllowed => (405, "POST required\n"),
            Self::PayloadTooLarge => (413, "payload too large\n"),
            Self::UnsupportedMediaType => (415, "application/json required\n"),
            Self::ShuttingDown => (503, "receiver shutting down\n"),
            Self::Overloaded => (503, "conversation intake overloaded\n"),
            Self::RuntimeUnavailable => (503, "async runtime unavailable\n"),
            Self::TimedOut => (503, "conversation intake timed out\n"),
            Self::RouteResolutionFailed => (503, "conversation route resolution failed\n"),
            Self::TemporarilyUnavailable => (503, "temporarily unavailable\n"),
        }
    }

    fn from_intake_error(route: &str, stage: &'static str, error: ConversationIntakeError) -> Self {
        match error {
            ConversationIntakeError::Unauthorized(reason) => {
                tracing::warn!(
                    event = "conversation_intake_unauthorized",
                    %route,
                    stage,
                    reason = %reason,
                );
                Self::Unauthorized
            }
            ConversationIntakeError::Malformed(reason) => {
                tracing::warn!(
                    event = "conversation_intake_malformed",
                    %route,
                    stage,
                    reason = %reason,
                );
                Self::MalformedRequest
            }
            ConversationIntakeError::Conflict(reason) => {
                tracing::warn!(
                    event = "conversation_intake_conflict",
                    %route,
                    stage,
                    reason = %reason,
                );
                Self::NotFound
            }
            ConversationIntakeError::Unavailable(reason) => {
                tracing::warn!(
                    event = "conversation_intake_unavailable",
                    %route,
                    stage,
                    error = %reason,
                );
                Self::TemporarilyUnavailable
            }
        }
    }

    fn respond(self, request: Request) {
        let (status, body) = self.status_and_body();
        let response = Response::from_string(body).with_status_code(status);
        if let Err(error) = request.respond(response) {
            tracing::warn!(event = "conversation_webhook_response_failed", error = %error);
        }
    }
}

struct CachedEndpoints {
    local_url: String,
    cluster_url: Option<String>,
    seed: String,
    endpoints: Arc<NatsEndpoints>,
}

/// Shared bounded supervisor for concurrent conversation ingress tasks spawned
/// off `serve_prepared`'s serial loop.
pub(super) struct ConversationIngressSupervisor {
    home: Home,
    computer: String,
    clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    intake: Arc<dyn ConversationIntake>,
    meter: CallMeter,
    admission: BoundedAdmission,
    endpoints_cache: Arc<Mutex<Option<CachedEndpoints>>>,
    deadline: Duration,
}

impl ConversationIngressSupervisor {
    pub(super) fn new(
        home: Home,
        computer: String,
        clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
        intake: Arc<dyn ConversationIntake>,
        meter: CallMeter,
    ) -> Self {
        Self {
            home,
            computer,
            clock,
            intake,
            meter,
            admission: BoundedAdmission::new(
                "conversation",
                MAX_CONCURRENT_CONVERSATION_REQUESTS,
                CONVERSATION_INGRESS_DEADLINE,
            ),
            endpoints_cache: Arc::new(Mutex::new(None)),
            deadline: CONVERSATION_INGRESS_DEADLINE,
        }
    }

    /// Dispatch a `/hooks/inbound/conversations/...` HTTP request off the
    /// serial loop into a bounded task. Returns immediately to keep probes,
    /// sign-in returns, and generic webhooks responsive.
    pub(super) fn dispatch(&self, request: Request) {
        let ticket = match self.admission.admit() {
            Ok(ticket) => ticket,
            Err(AdmissionRefusal::ShuttingDown) => {
                IngressResponse::ShuttingDown.respond(request);
                return;
            }
            Err(AdmissionRefusal::Overloaded) => {
                tracing::warn!(
                    event = "conversation_intake_overloaded",
                    "rejected conversation webhook due to concurrency limit"
                );
                IngressResponse::Overloaded.respond(request);
                return;
            }
            Err(AdmissionRefusal::RuntimeUnavailable) => {
                IngressResponse::RuntimeUnavailable.respond(request);
                return;
            }
        };

        let job = RequestJob {
            home: self.home.clone(),
            computer: self.computer.clone(),
            clock: Arc::clone(&self.clock),
            intake: Arc::clone(&self.intake),
            meter: self.meter.clone(),
            endpoints_cache: Arc::clone(&self.endpoints_cache),
            shutdown: ticket.shutdown_receiver(),
            budget: self.deadline,
        };
        ticket.spawn(async move {
            handle_request(request, job).await;
        });
    }

    /// Signal cancellation and drain in-flight conversation requests up to the
    /// configured [`BoundedAdmission`] drain budget.
    pub(super) fn shutdown_and_drain(&self) {
        self.admission.shutdown_and_drain();
    }
}

struct RequestJob {
    home: Home,
    computer: String,
    clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    intake: Arc<dyn ConversationIntake>,
    meter: CallMeter,
    endpoints_cache: Arc<Mutex<Option<CachedEndpoints>>>,
    shutdown: watch::Receiver<bool>,
    budget: Duration,
}

async fn handle_request(mut request: Request, job: RequestJob) {
    let RequestJob {
        home,
        computer,
        clock,
        intake,
        meter,
        endpoints_cache,
        mut shutdown,
        budget,
    } = job;
    let deadline = Instant::now() + budget;

    // 1. Validate HTTP method, exact route token, bounded headers, and JSON content type.
    let (route_token, authorization) = match parse_http_envelope(&request) {
        Ok(parsed) => parsed,
        Err(response) => {
            response.respond(request);
            return;
        }
    };

    // 2. Read bounded HTTP body off the serial loop (spawn_blocking so blocking
    //    socket reads never stall Tokio worker threads).
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() || *shutdown.borrow() {
        IngressResponse::TimedOut.respond(request);
        return;
    }
    let read_result = tokio::select! {
        biased;
        _ = shutdown.wait_for(|stop| *stop) => {
            return;
        }
        res = tokio::time::timeout(remaining, tokio::task::spawn_blocking(move || {
            let body = read_bounded_body(&mut request);
            (request, body)
        })) => res,
    };
    let (request, body) = match read_result {
        Ok(Ok((req, Ok(body)))) => (req, body),
        Ok(Ok((req, Err(response)))) => {
            response.respond(req);
            return;
        }
        Ok(Err(error)) => {
            tracing::warn!(
                event = "conversation_intake_body_read_task_failed",
                route = %route_token,
                %error,
            );
            return;
        }
        Err(_) => {
            tracing::warn!(
                event = "conversation_intake_body_read_timed_out",
                route = %route_token,
            );
            return;
        }
    };

    // 3. Load current committed route declaration for `<route_token>`.
    let route_lookup = tokio::task::spawn_blocking({
        let home = home.clone();
        let computer = computer.clone();
        let route_token = route_token.clone();
        move || resolve_declared_route(&home, &computer, &route_token)
    })
    .await;
    let (route, nats_settings) = match route_lookup {
        Ok(Ok(found)) => found,
        Ok(Err(response)) => {
            response.respond(request);
            return;
        }
        Err(error) => {
            tracing::warn!(
                event = "conversation_route_resolution_task_failed",
                route = %route_token,
                %error,
            );
            IngressResponse::RouteResolutionFailed.respond(request);
            return;
        }
    };

    // 4. Verify provider signature and translate addressed activity under the
    //    single monotonic deadline (public route identity ONLY).
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() || *shutdown.borrow() {
        IngressResponse::TimedOut.respond(request);
        return;
    }
    let verify_fut = intake.verify_http(ConversationIngressRequest {
        route: &route,
        authorization: authorization.as_deref(),
        body: &body,
        deadline,
    });
    let verified = tokio::select! {
        biased;
        _ = shutdown.wait_for(|stop| *stop) => {
            IngressResponse::ShuttingDown.respond(request);
            return;
        }
        res = tokio::time::timeout(remaining, verify_fut) => match res {
            Ok(outcome) => outcome,
            Err(_) => Err(ConversationIntakeError::Unavailable(
                "conversation verification timed out".into(),
            )),
        },
    };

    let response = match verified {
        Ok(ConversationVerifyOutcome::Ignored) => IngressResponse::Ignored,
        Err(error) => IngressResponse::from_intake_error(&route.route, "verify", error),
        Ok(ConversationVerifyOutcome::Addressed(submission)) => {
            let endpoints = cached_endpoints(&endpoints_cache, &nats_settings);
            if !route.is_remote() {
                accept_local(&home, &intake, &endpoints, &route, submission, deadline).await
            } else {
                accept_remote(
                    &home,
                    &endpoints,
                    &route,
                    submission,
                    deadline,
                    clock.as_ref(),
                )
                .await
            }
        }
    };

    // 5. Respond to the provider FIRST, before outside-call meter handover.
    response.respond(request);

    // 6. Hand off nonempty outside-call meter counts off the serial loop and
    //    outside the provider deadline.
    if !meter.is_empty() {
        let snapshot = meter.drain();
        let now = clock();
        if let Err(error) = tokio::task::spawn_blocking(move || {
            crate::outside_calls::record_handover(&home, snapshot, now);
        })
        .await
        {
            tracing::warn!(
                event = "conversation_intake_meter_handover_failed",
                %error,
            );
        }
    }
}

async fn accept_local(
    home: &Home,
    intake: &Arc<dyn ConversationIntake>,
    endpoints: &Arc<NatsEndpoints>,
    route: &ConversationRoute,
    submission: crate::interfaces::AcceptedConversationSubmission,
    deadline: Instant,
) -> IngressResponse {
    let target = route.identity();
    let check = tokio::task::spawn_blocking({
        let home = home.clone();
        let intake = Arc::clone(intake);
        let msg_id = submission.msg_id.clone();
        let payload = submission.payload.clone();
        move || intake.validate_local_acceptance(&home, None, &target, &msg_id, &payload)
    })
    .await;

    match check {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            return IngressResponse::from_intake_error(&route.route, "local_validate", error);
        }
        Err(error) => {
            tracing::warn!(
                event = "conversation_local_validate_task_failed",
                route = %route.route,
                %error,
            );
            return IngressResponse::TemporarilyUnavailable;
        }
    }

    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        tracing::warn!(
            event = "conversation_local_deadline_expired",
            route = %route.route,
        );
        return IngressResponse::TemporarilyUnavailable;
    }
    let client = match endpoints.local_endpoint_within(remaining).await {
        Ok(client) => client,
        Err(error) => {
            tracing::warn!(
                event = "conversation_local_nats_connect_failed",
                route = %route.route,
                %error,
            );
            return IngressResponse::TemporarilyUnavailable;
        }
    };
    match publish_local_conversation_within(
        &client,
        &submission.msg_id,
        submission.payload,
        deadline,
    )
    .await
    {
        Ok(_) => IngressResponse::Accepted,
        Err(error) => {
            tracing::warn!(
                event = "conversation_local_publish_failed",
                route = %route.route,
                error = %error,
            );
            IngressResponse::TemporarilyUnavailable
        }
    }
}

async fn accept_remote(
    home: &Home,
    endpoints: &Arc<NatsEndpoints>,
    route: &ConversationRoute,
    submission: crate::interfaces::AcceptedConversationSubmission,
    deadline: Instant,
    clock: &(dyn Fn() -> Timestamp + Send + Sync),
) -> IngressResponse {
    let Some(pairing) = route.pairing() else {
        tracing::warn!(
            event = "conversation_remote_pairing_missing",
            route = %route.route,
        );
        return IngressResponse::NotFound;
    };
    let secret_res = tokio::task::spawn_blocking({
        let home = home.clone();
        let key_ref = pairing.ingress_private_key.clone();
        move || resolve_secret_from(&home, &SecretSource::Machine, &key_ref)
    })
    .await;
    let ingress_seed = match secret_res {
        Ok(Ok(seed)) => seed,
        Ok(Err(error)) => {
            tracing::warn!(
                event = "conversation_remote_key_resolve_failed",
                route = %route.route,
                %error,
            );
            return IngressResponse::TemporarilyUnavailable;
        }
        Err(error) => {
            tracing::warn!(
                event = "conversation_remote_key_task_failed",
                route = %route.route,
                %error,
            );
            return IngressResponse::TemporarilyUnavailable;
        }
    };

    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        tracing::warn!(
            event = "conversation_remote_deadline_expired",
            route = %route.route,
        );
        return IngressResponse::TemporarilyUnavailable;
    }
    let client = match endpoints.cluster_tls_endpoint_within(remaining).await {
        Ok(client) => client,
        Err(error) => {
            tracing::warn!(
                event = "conversation_remote_cluster_connect_failed",
                route = %route.route,
                %error,
            );
            return IngressResponse::TemporarilyUnavailable;
        }
    };
    match send_remote_submission(
        &client,
        route,
        IngressRelayKeys {
            ingress_private_seed: &ingress_seed,
            ingress_public_key: &pairing.ingress_public_key,
            destination_public_key: &pairing.destination_public_key,
        },
        submission,
        deadline,
        clock,
    )
    .await
    {
        Ok(()) => IngressResponse::Accepted,
        Err(RelayError::Rejected(reason)) => {
            tracing::warn!(
                event = "conversation_remote_relay_rejected",
                route = %route.route,
                reason = %reason,
            );
            IngressResponse::NotFound
        }
        Err(RelayError::InvalidConfig(reason)) => {
            tracing::warn!(
                event = "conversation_remote_relay_misconfigured",
                route = %route.route,
                reason = %reason,
            );
            IngressResponse::TemporarilyUnavailable
        }
        Err(RelayError::Unavailable(reason)) => {
            tracing::warn!(
                event = "conversation_remote_relay_unavailable",
                route = %route.route,
                reason = %reason,
            );
            IngressResponse::TemporarilyUnavailable
        }
    }
}

fn parse_http_envelope(request: &Request) -> Result<(String, Option<String>), IngressResponse> {
    if request.method() != &Method::Post {
        return Err(IngressResponse::MethodNotAllowed);
    }
    let url = request.url();
    let Some(token) = url.strip_prefix(CONVERSATION_INGRESS_PREFIX) else {
        return Err(IngressResponse::NotFound);
    };
    if !is_valid_route_token(token) {
        return Err(IngressResponse::NotFound);
    }

    if request.headers().len() > CONVERSATION_INGRESS_MAX_HEADERS {
        return Err(IngressResponse::TooManyHeaders);
    }

    let mut content_type: Option<&str> = None;
    let mut authorization: Option<String> = None;
    for header in request.headers() {
        let val = header.value.as_str();
        if val.len() > CONVERSATION_INGRESS_MAX_HEADER_VALUE_BYTES {
            return Err(IngressResponse::HeaderTooLarge);
        }
        let name = header.field.as_str().as_str();
        if name.eq_ignore_ascii_case("content-type") {
            if content_type.is_some() {
                return Err(IngressResponse::DuplicateContentType);
            }
            content_type = Some(val);
        } else if name.eq_ignore_ascii_case("authorization") {
            if authorization.is_some() {
                return Err(IngressResponse::Unauthorized);
            }
            authorization = Some(val.to_owned());
        }
    }

    let is_json = content_type.is_some_and(|ct| {
        ct.split(';')
            .next()
            .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"))
    });
    if !is_json {
        return Err(IngressResponse::UnsupportedMediaType);
    }

    if request
        .body_length()
        .is_some_and(|len| len > CONVERSATION_INGRESS_MAX_BODY_BYTES)
    {
        return Err(IngressResponse::PayloadTooLarge);
    }

    Ok((token.to_owned(), authorization))
}

fn read_bounded_body(request: &mut Request) -> Result<Vec<u8>, IngressResponse> {
    let mut body = Vec::new();
    let limit = (CONVERSATION_INGRESS_MAX_BODY_BYTES + 1) as u64;
    request
        .as_reader()
        .take(limit)
        .read_to_end(&mut body)
        .map_err(|_| IngressResponse::UnreadableBody)?;
    if body.len() > CONVERSATION_INGRESS_MAX_BODY_BYTES {
        return Err(IngressResponse::PayloadTooLarge);
    }
    Ok(body)
}

fn resolve_declared_route(
    home: &Home,
    computer: &str,
    route_token: &str,
) -> Result<(ConversationRoute, NatsSettings), IngressResponse> {
    let global = Configuration::load_global(home).map_err(|error| {
        tracing::warn!(event = "conversation_route_global_load_failed", error = %error);
        IngressResponse::TemporarilyUnavailable
    })?;
    let ingress = global.ingress().map_err(|error| {
        tracing::warn!(event = "conversation_route_ingress_failed", error = %error);
        IngressResponse::TemporarilyUnavailable
    })?;
    if ingress.computer.as_str() != computer {
        tracing::warn!(event = "conversation_route_computer_mismatch");
        return Err(IngressResponse::TemporarilyUnavailable);
    }
    let routes = global.conversation_routes().map_err(|error| {
        tracing::warn!(
            event = "conversation_route_config_invalid",
            route = %route_token,
            %error,
        );
        IngressResponse::NotFound
    })?;
    let route = routes
        .get(route_token)
        .cloned()
        .ok_or(IngressResponse::NotFound)?;
    let nats = global.nats().map_err(|error| {
        tracing::warn!(event = "conversation_route_nats_failed", error = %error);
        IngressResponse::TemporarilyUnavailable
    })?;
    Ok((route, nats))
}

fn cached_endpoints(
    slot: &Mutex<Option<CachedEndpoints>>,
    settings: &NatsSettings,
) -> Arc<NatsEndpoints> {
    let cluster_url = settings.cluster.as_ref().map(|c| c.url().to_owned());
    let mut guard = slot.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(existing) = guard.as_ref()
        && existing.local_url == settings.local
        && existing.cluster_url == cluster_url
        && existing.seed == settings.seed
    {
        return Arc::clone(&existing.endpoints);
    }
    let endpoints = Arc::new(NatsEndpoints::new(settings.clone()));
    *guard = Some(CachedEndpoints {
        local_url: settings.local.clone(),
        cluster_url,
        seed: settings.seed.clone(),
        endpoints: Arc::clone(&endpoints),
    });
    endpoints
}
