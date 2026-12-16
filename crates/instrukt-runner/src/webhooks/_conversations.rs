//! Bounded asynchronous intake for `POST /hooks/inbound/conversations/<route>`
//! (`@architecture#Intake and acknowledgement` & `@architecture#Synchronous callers and cost`).
//!
//! Dispatches off `webhooks.rs`'s serial HTTP accept loop into bounded,
//! supervised Tokio tasks with immediate 503 overload refusal, monotonic
//! deadline budgeting below Microsoft's 10–15s window, local JetStream PubAck
//! or reciprocal-XKey remote Core NATS relay, drained shutdown, and post-reply
//! outside-call meter handover.

use std::io::Read as _;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use instrukt_core::config::{
    Configuration, ConversationRoute, NatsSettings, SecretSource, is_valid_route_token,
    resolve_secret_from,
};
use instrukt_core::home::Home;
use instrukt_outside::CallMeter;
use jiff::Timestamp;
use tiny_http::{Method, Request, Response};
use tokio::sync::{Notify, Semaphore, watch};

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

/// Single monotonic deadline covering body read, signature verification,
/// key refresh, NATS connect/flush/exchange, PubAck, and response handoff
/// (kept strictly below Microsoft Teams' 10–15s webhook timeout).
pub(super) const CONVERSATION_INGRESS_DEADLINE: Duration = Duration::from_secs(8);

/// Maximum raw HTTP body bytes accepted for a conversation webhook delivery.
const MAX_CONVERSATION_BODY_BYTES: usize = 256 * 1024;

/// Maximum header count accepted on a conversation webhook request.
const MAX_CONVERSATION_HEADERS: usize = 64;

/// Maximum single header value length accepted (covers Bot Framework JWTs).
const MAX_CONVERSATION_HEADER_BYTES: usize = 16 * 1024;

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
    intake: Option<Arc<dyn ConversationIntake>>,
    meter: Option<CallMeter>,
    permits: Arc<Semaphore>,
    in_flight: Arc<AtomicUsize>,
    drained: Arc<Notify>,
    shutdown_tx: watch::Sender<bool>,
    shutdown_rx: watch::Receiver<bool>,
    endpoints_cache: Arc<Mutex<Option<CachedEndpoints>>>,
    deadline: Duration,
}

impl ConversationIngressSupervisor {
    pub(super) fn new(
        home: Home,
        computer: String,
        clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
        intake: Option<Arc<dyn ConversationIntake>>,
        meter: Option<CallMeter>,
    ) -> Self {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        Self {
            home,
            computer,
            clock,
            intake,
            meter,
            permits: Arc::new(Semaphore::new(MAX_CONCURRENT_CONVERSATION_REQUESTS)),
            in_flight: Arc::new(AtomicUsize::new(0)),
            drained: Arc::new(Notify::new()),
            shutdown_tx,
            shutdown_rx,
            endpoints_cache: Arc::new(Mutex::new(None)),
            deadline: CONVERSATION_INGRESS_DEADLINE,
        }
    }

    /// Dispatch a `/hooks/inbound/conversations/...` HTTP request off the
    /// serial loop into a bounded task. Returns immediately to keep probes,
    /// sign-in returns, and generic webhooks responsive.
    pub(super) fn dispatch(&self, request: Request) {
        if *self.shutdown_rx.borrow() {
            respond_plain(request, 503, "receiver shutting down\n");
            return;
        }
        let Ok(permit) = Arc::clone(&self.permits).try_acquire_owned() else {
            respond_plain(request, 503, "conversation intake overloaded\n");
            return;
        };
        let Ok(rt) = instrukt_outside::runtime::runtime() else {
            drop(permit);
            respond_plain(request, 503, "async runtime unavailable\n");
            return;
        };

        let job = RequestJob {
            home: self.home.clone(),
            computer: self.computer.clone(),
            clock: Arc::clone(&self.clock),
            intake: self.intake.clone(),
            meter: self.meter.clone(),
            endpoints_cache: Arc::clone(&self.endpoints_cache),
            shutdown: self.shutdown_rx.clone(),
            budget: self.deadline,
        };
        let in_flight = Arc::clone(&self.in_flight);
        let drained = Arc::clone(&self.drained);

        in_flight.fetch_add(1, Ordering::AcqRel);
        rt.spawn(async move {
            let _permit = permit;
            let _guard = InFlightGuard { in_flight, drained };
            handle_request(request, job).await;
        });
    }

    /// Signal cancellation and drain in-flight conversation requests up to
    /// `self.deadline`.
    pub(super) fn shutdown_and_drain(&self) {
        self.shutdown_tx.send_replace(true);
        if self.in_flight.load(Ordering::Acquire) == 0 {
            return;
        }
        let Ok(rt) = instrukt_outside::runtime::runtime() else {
            return;
        };
        let in_flight = Arc::clone(&self.in_flight);
        let drained = Arc::clone(&self.drained);
        let grace = self.deadline;
        rt.block_on(async move {
            let _ = tokio::time::timeout(grace, async move {
                while in_flight.load(Ordering::Acquire) > 0 {
                    drained.notified().await;
                }
            })
            .await;
        });
    }
}

struct InFlightGuard {
    in_flight: Arc<AtomicUsize>,
    drained: Arc<Notify>,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if self.in_flight.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.drained.notify_waiters();
        }
    }
}

struct RequestJob {
    home: Home,
    computer: String,
    clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    intake: Option<Arc<dyn ConversationIntake>>,
    meter: Option<CallMeter>,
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
        Err((status, body)) => {
            respond_plain(request, status, body);
            return;
        }
    };

    let Some(intake) = intake else {
        respond_plain(request, 503, "conversation intake unavailable\n");
        return;
    };

    // 2. Read bounded HTTP body off the serial loop (spawn_blocking so blocking
    //    socket reads never stall Tokio worker threads).
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() || *shutdown.borrow() {
        respond_plain(request, 503, "conversation intake timed out\n");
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
        Ok(Ok((req, Err((status, msg))))) => {
            respond_plain(req, status, msg);
            return;
        }
        Ok(Err(_)) | Err(_) => {
            // Task panicked or timed out reading the body; drop connection cleanly.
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
        Ok(Err((status, msg))) => {
            respond_plain(request, status, msg);
            return;
        }
        Err(_) => {
            respond_plain(request, 503, "conversation route resolution failed\n");
            return;
        }
    };

    // 4. Verify provider signature and translate addressed activity under the
    //    single monotonic deadline (public route identity ONLY).
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() || *shutdown.borrow() {
        respond_plain(request, 503, "conversation intake timed out\n");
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
            respond_plain(request, 503, "receiver shutting down\n");
            return;
        }
        res = tokio::time::timeout(remaining, verify_fut) => match res {
            Ok(outcome) => outcome,
            Err(_) => Err(ConversationIntakeError::Unavailable(
                "conversation verification timed out".into(),
            )),
        },
    };

    let (status, reply_body): (u16, &'static str) = match verified {
        Ok(ConversationVerifyOutcome::Ignored) => (200, "ignored\n"),
        Err(ConversationIntakeError::Unauthorized) => (401, "unauthorized\n"),
        Err(ConversationIntakeError::Malformed) => (400, "malformed request\n"),
        Err(ConversationIntakeError::Conflict) => (404, "route not found\n"),
        Err(ConversationIntakeError::Unavailable(reason)) => {
            tracing::warn!(
                event = "conversation_intake_unavailable",
                route = %route.route,
                error = %reason,
            );
            (503, "temporarily unavailable\n")
        }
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
    respond_plain(request, status, reply_body);

    // 6. Hand off nonempty outside-call meter counts off the serial loop and
    //    outside the provider deadline (`@architecture#Synchronous callers and cost`).
    if let Some(meter) = meter
        && !meter.is_empty()
    {
        let snapshot = meter.drain();
        let now = clock();
        let _ = tokio::task::spawn_blocking(move || {
            crate::outside_calls::record_handover(&home, snapshot, now);
        })
        .await;
    }
}

async fn accept_local(
    home: &Home,
    intake: &Arc<dyn ConversationIntake>,
    endpoints: &Arc<NatsEndpoints>,
    route: &ConversationRoute,
    submission: crate::interfaces::AcceptedConversationSubmission,
    deadline: Instant,
) -> (u16, &'static str) {
    let check = tokio::task::spawn_blocking({
        let home = home.clone();
        let intake = Arc::clone(intake);
        let route = route.clone();
        let msg_id = submission.msg_id.clone();
        let payload = submission.payload.clone();
        move || intake.validate_local_acceptance(&home, None, &route, &msg_id, &payload)
    })
    .await;

    match check {
        Ok(Ok(())) => {}
        Ok(Err(ConversationIntakeError::Unauthorized)) => return (401, "unauthorized\n"),
        Ok(Err(ConversationIntakeError::Malformed)) => return (400, "malformed request\n"),
        Ok(Err(ConversationIntakeError::Conflict)) => return (404, "route not found\n"),
        Ok(Err(ConversationIntakeError::Unavailable(_))) | Err(_) => {
            return (503, "temporarily unavailable\n");
        }
    }

    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return (503, "temporarily unavailable\n");
    }
    let Ok(client) = endpoints.local_endpoint_within(remaining).await else {
        return (503, "temporarily unavailable\n");
    };
    match publish_local_conversation_within(
        &client,
        &submission.msg_id,
        submission.payload,
        deadline,
    )
    .await
    {
        Ok(_) => (200, "accepted\n"),
        Err(error) => {
            tracing::warn!(
                event = "conversation_local_publish_failed",
                route = %route.route,
                error = %error,
            );
            (503, "temporarily unavailable\n")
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
) -> (u16, &'static str) {
    let Some(pairing) = &route.pairing else {
        return (404, "route not found\n");
    };
    let secret_res = tokio::task::spawn_blocking({
        let home = home.clone();
        let key_ref = pairing.ingress_private_key.clone();
        move || resolve_secret_from(&home, &SecretSource::Machine, &key_ref)
    })
    .await;
    let ingress_seed = match secret_res {
        Ok(Ok(seed)) => seed,
        _ => return (503, "temporarily unavailable\n"),
    };

    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return (503, "temporarily unavailable\n");
    }
    let Ok(client) = endpoints.cluster_tls_endpoint_within(remaining).await else {
        return (503, "temporarily unavailable\n");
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
        Ok(()) => (200, "accepted\n"),
        Err(RelayError::Rejected(_)) => (404, "route not found\n"),
        Err(RelayError::InvalidConfig(_) | RelayError::Unavailable(_)) => {
            (503, "temporarily unavailable\n")
        }
    }
}

fn parse_http_envelope(request: &Request) -> Result<(String, Option<String>), (u16, &'static str)> {
    if request.method() != &Method::Post {
        return Err((405, "POST required\n"));
    }
    let url = request.url();
    let Some(token) = url.strip_prefix(CONVERSATION_INGRESS_PREFIX) else {
        return Err((404, "route not found\n"));
    };
    if !is_valid_route_token(token) {
        return Err((404, "route not found\n"));
    }

    if request.headers().len() > MAX_CONVERSATION_HEADERS {
        return Err((400, "too many headers\n"));
    }

    let mut content_type: Option<&str> = None;
    let mut authorization: Option<String> = None;
    for header in request.headers() {
        let val = header.value.as_str();
        if val.len() > MAX_CONVERSATION_HEADER_BYTES {
            return Err((400, "header too large\n"));
        }
        let name = header.field.as_str().as_str();
        if name.eq_ignore_ascii_case("content-type") {
            if content_type.is_some() {
                return Err((400, "duplicate content-type\n"));
            }
            content_type = Some(val);
        } else if name.eq_ignore_ascii_case("authorization") {
            if authorization.is_some() {
                return Err((401, "unauthorized\n"));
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
        return Err((415, "application/json required\n"));
    }

    if request
        .body_length()
        .is_some_and(|len| len > MAX_CONVERSATION_BODY_BYTES)
    {
        return Err((413, "payload too large\n"));
    }

    Ok((token.to_owned(), authorization))
}

fn read_bounded_body(request: &mut Request) -> Result<Vec<u8>, (u16, &'static str)> {
    let mut body = Vec::new();
    let limit = (MAX_CONVERSATION_BODY_BYTES + 1) as u64;
    request
        .as_reader()
        .take(limit)
        .read_to_end(&mut body)
        .map_err(|_| (400, "unreadable body\n"))?;
    if body.len() > MAX_CONVERSATION_BODY_BYTES {
        return Err((413, "payload too large\n"));
    }
    Ok(body)
}

fn resolve_declared_route(
    home: &Home,
    computer: &str,
    route_token: &str,
) -> Result<(ConversationRoute, NatsSettings), (u16, &'static str)> {
    let global = Configuration::load_global(home).map_err(|error| {
        tracing::warn!(event = "conversation_route_global_load_failed", error = %error);
        (503, "temporarily unavailable\n")
    })?;
    let ingress = global.ingress().map_err(|error| {
        tracing::warn!(event = "conversation_route_ingress_failed", error = %error);
        (503, "temporarily unavailable\n")
    })?;
    if ingress.computer.as_str() != computer {
        tracing::warn!(event = "conversation_route_computer_mismatch");
        return Err((503, "temporarily unavailable\n"));
    }
    let routes = global
        .conversation_routes()
        .map_err(|_| (404, "route not found\n"))?;
    let route = routes
        .get(route_token)
        .cloned()
        .ok_or((404, "route not found\n"))?;
    let nats = global.nats().map_err(|error| {
        tracing::warn!(event = "conversation_route_nats_failed", error = %error);
        (503, "temporarily unavailable\n")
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

fn respond_plain(request: Request, status: u16, body: &'static str) {
    let response = Response::from_string(body).with_status_code(status);
    if let Err(error) = request.respond(response) {
        tracing::warn!(event = "conversation_webhook_response_failed", error = %error);
    }
}
