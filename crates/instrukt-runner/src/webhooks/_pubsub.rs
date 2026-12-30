//! Bounded asynchronous Google Cloud Pub/Sub OIDC push intake for
//! `verify: google-pubsub` webhook sources
//! (`project/instrukt/spec/feature/company/mail-arrival-events`,
//! `project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework`).
//!
//! Runs off `webhooks.rs`'s serial HTTP accept loop via [`BoundedAdmission`],
//! verifies Google OIDC bearer JWTs against cached JWKS (pinning `iss`, exact
//! `aud`, `exp`/`nbf`, `email_verified: true`, and exact declared
//! `service_account` `email`), claims deliveries on `message.messageId`
//! (immune to `deliveryAttempt` changes), maps company inbox addresses to
//! configured `inboxes.<key>` at ingress, and publishes only `{"inbox": "<key>"}`
//! (never raw addresses, Pub/Sub payloads, or pushed `historyId` values).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use instrukt_core::config::{Configuration, WebhookProtocol};
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_outside::CallMeter;
use jiff::Timestamp;
use jsonwebtoken::jwk::JwkSet;
use jsonwebtoken::{DecodingKey, Validation, decode, decode_header};
use serde::Deserialize;
use serde_json::{Map, Value};
use tiny_http::{Method, Request, Response};

use super::_admission::{AdmissionRefusal, BoundedAdmission};
use super::_protocol::read_bounded_body;
use super::{HomeKind, declaring, header, route};
use crate::events::{EventEnvelope, EventRef, ReferenceKind, occurrence_id};
use crate::mcp::_id_token::{
    ID_TOKEN_CLOCK_SKEW_SECS, is_supported_asymmetric_alg, parse_jwks, select_signing_jwk,
};

/// Default Google OIDC JWKS endpoint for Cloud Pub/Sub push JWT verification.
pub const GOOGLE_JWKS_URL: &str = "https://www.googleapis.com/oauth2/v3/certs";

/// Optional loopback-only environment override for the Google JWKS URL in local tests.
pub const GOOGLE_JWKS_URL_ENV: &str = "INSTRUKT_GOOGLE_JWKS_URL";

/// Allowed Google OIDC issuers for Cloud Pub/Sub push JWTs.
const GOOGLE_ISSUERS: &[&str] = &["https://accounts.google.com", "accounts.google.com"];

const MAX_CONCURRENT_PUBSUB_REQUESTS: usize = 16;
const PUBSUB_INGRESS_DEADLINE: Duration = Duration::from_secs(15);
const MAX_PUBSUB_BODY_BYTES: usize = 256 * 1024;
const JWKS_CACHE_TTL: Duration = Duration::from_secs(5 * 60);
const JWKS_FETCH_TIMEOUT: Duration = Duration::from_secs(10);

struct CachedJwks {
    url: String,
    jwks: JwkSet,
    fetched_at: Instant,
}

#[derive(Deserialize)]
struct PubsubJwtClaims {
    iss: String,
    aud: Value,
    exp: i64,
    #[serde(default)]
    nbf: Option<i64>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    email_verified: Option<bool>,
}

#[derive(Deserialize)]
struct PubsubEnvelope {
    message: PubsubMessage,
}

#[derive(Deserialize)]
struct PubsubMessage {
    data: String,
    #[serde(rename = "messageId")]
    message_id: String,
}

#[derive(Deserialize)]
struct GmailPushPayload {
    #[serde(rename = "emailAddress")]
    email_address: String,
}

/// Resolves the Google JWKS endpoint, permitting an explicit loopback HTTP
/// override in `INSTRUKT_GOOGLE_JWKS_URL` for local tests.
pub(crate) fn resolved_jwks_url() -> Result<String, &'static str> {
    match std::env::var(GOOGLE_JWKS_URL_ENV) {
        Ok(raw) if !raw.trim().is_empty() => {
            let trimmed = raw.trim();
            if is_loopback_http_url(trimmed) {
                Ok(trimmed.to_owned())
            } else {
                Err("INSTRUKT_GOOGLE_JWKS_URL must be a loopback http URL")
            }
        }
        _ => Ok(GOOGLE_JWKS_URL.to_owned()),
    }
}

pub(crate) fn is_loopback_http_url(raw: &str) -> bool {
    let Ok(url) = url::Url::parse(raw) else {
        return false;
    };
    if url.scheme() != "http" || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    matches!(
        url.host_str(),
        Some("127.0.0.1" | "localhost" | "[::1]" | "::1")
    )
}

/// Bounded asynchronous supervisor handling `verify: google-pubsub` endpoints
/// off `webhooks.rs`'s serial accept loop.
pub(super) struct PubsubIngressSupervisor {
    home: Home,
    computer: String,
    clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    meter: CallMeter,
    admission: BoundedAdmission,
    jwks_cache: Arc<Mutex<Option<CachedJwks>>>,
}

impl PubsubIngressSupervisor {
    pub(super) fn new(
        home: Home,
        computer: String,
        clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
        meter: CallMeter,
    ) -> Self {
        Self {
            home,
            computer,
            clock,
            meter,
            admission: BoundedAdmission::new(
                "pubsub",
                MAX_CONCURRENT_PUBSUB_REQUESTS,
                PUBSUB_INGRESS_DEADLINE,
            ),
            jwks_cache: Arc::new(Mutex::new(None)),
        }
    }

    pub(super) fn shutdown_and_drain(&self) {
        self.admission.shutdown_and_drain();
    }

    /// Returns `true` when `url` resolves to a declared `verify: google-pubsub`
    /// webhook source on this computer.
    pub(super) fn matches_route(&self, url: &str) -> bool {
        let Some((kind, slug, domain)) = route(url) else {
            return false;
        };
        let Ok(decl) = declaring(&self.home, kind, slug) else {
            return false;
        };
        decl.sources
            .webhooks()
            .ok()
            .and_then(|sources| sources.get(&domain).cloned())
            .and_then(|src| src.protocol().ok())
            == Some(WebhookProtocol::GooglePubsub)
    }

    pub(super) fn dispatch(&self, request: Request) {
        let ticket = match self.admission.admit() {
            Ok(ticket) => ticket,
            Err(refusal) => {
                let reason = match refusal {
                    AdmissionRefusal::ShuttingDown => "shutting_down",
                    AdmissionRefusal::Overloaded => "overloaded",
                    AdmissionRefusal::RuntimeUnavailable => "runtime_unavailable",
                };
                tracing::warn!(event = "pubsub_ingress_unavailable", reason);
                let _ = request.respond(
                    Response::from_string("pubsub intake unavailable\n").with_status_code(503),
                );
                return;
            }
        };
        let home = self.home.clone();
        let computer = self.computer.clone();
        let clock = Arc::clone(&self.clock);
        let meter = self.meter.clone();
        let jwks_cache = Arc::clone(&self.jwks_cache);
        let _ = std::thread::Builder::new()
            .name("instrukt-pubsub-ingress".into())
            .spawn(move || {
                let _ticket = ticket;
                let mut request = request;
                let (status, body) = handle_pubsub_request(
                    &home,
                    &computer,
                    &mut request,
                    clock(),
                    &meter,
                    &jwks_cache,
                );
                let response = Response::from_string(body).with_status_code(status);
                if let Err(error) = request.respond(response) {
                    tracing::warn!(event = "pubsub_response_failed", error = %error);
                }
            });
    }
}

fn fetch_jwks_cached(
    cache: &Arc<Mutex<Option<CachedJwks>>>,
    meter: &CallMeter,
    force_refresh: bool,
) -> Result<JwkSet, String> {
    let url = resolved_jwks_url().map_err(str::to_owned)?;
    if !force_refresh {
        let guard = cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(cached) = guard.as_ref()
            && cached.url == url
            && cached.fetched_at.elapsed() < JWKS_CACHE_TTL
        {
            return Ok(cached.jwks.clone());
        }
    }
    let client = instrukt_outside::http::build_direct_single_send_client(
        &instrukt_outside::http::ClientConfig {
            connect_timeout: Duration::from_secs(5),
            request_timeout: JWKS_FETCH_TIMEOUT,
            follow_redirects: false,
            ..instrukt_outside::http::ClientConfig::default()
        },
    )
    .map_err(|_| "failed to construct JWKS HTTP client".to_owned())?;
    let call_key = instrukt_outside::CallKey::new(
        "google-oidc",
        instrukt_outside::http::origin_scope(&url),
        "webhooks.pubsub.jwks",
    );
    let body = instrukt_outside::runtime::block_on(async {
        let resp = instrukt_outside::http::send_metered(
            client.get(&url),
            meter,
            &call_key,
            instrukt_outside::ChargeRule::AllCharged,
        )
        .await
        .map_err(|_| "JWKS endpoint unreachable".to_owned())?;
        if !resp.status().is_success() {
            return Err(format!(
                "JWKS endpoint returned HTTP {}",
                resp.status().as_u16()
            ));
        }
        let bytes = instrukt_outside::http::read_bounded_body(resp, 512 * 1024)
            .await
            .map_err(|_| "JWKS response exceeded size limit".to_owned())?;
        String::from_utf8(bytes).map_err(|_| "JWKS response was not UTF-8".to_owned())
    })
    .map_err(|_| "async runtime unavailable for JWKS fetch".to_owned())??;
    let jwks = parse_jwks(&body).map_err(str::to_owned)?;
    let mut guard = cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *guard = Some(CachedJwks {
        url,
        jwks: jwks.clone(),
        fetched_at: Instant::now(),
    });
    Ok(jwks)
}

fn audience_matches(claim: &Value, expected: &str) -> bool {
    let expected = expected.trim_end_matches('/');
    match claim {
        Value::String(s) => s.trim_end_matches('/') == expected,
        Value::Array(items) => items.iter().any(|v| {
            v.as_str()
                .is_some_and(|s| s.trim_end_matches('/') == expected)
        }),
        _ => false,
    }
}

/// Verifies a Google Cloud Pub/Sub OIDC JWT against `jwks`, pinning asymmetric
/// algorithm, `iss`, exact `aud`, `exp`/`nbf` at `now`, `email_verified: true`,
/// and exact `email == expected_service_account`.
pub(crate) fn verify_pubsub_jwt_with_jwks(
    token: &str,
    expected_audience: &str,
    expected_service_account: &str,
    now: Timestamp,
    jwks: &JwkSet,
) -> Result<(), &'static str> {
    let header = decode_header(token).map_err(|_| "invalid_jwt_header")?;
    if !is_supported_asymmetric_alg(header.alg) {
        return Err("unsupported_jwt_alg");
    }
    let jwk =
        select_signing_jwk(jwks, header.alg, header.kid.as_deref()).ok_or("signing_key_missing")?;
    let key = DecodingKey::from_jwk(jwk).map_err(|_| "invalid_jwk")?;
    let mut validation = Validation::new(header.alg);
    validation.validate_exp = false;
    validation.validate_nbf = false;
    validation.validate_aud = false;
    validation.required_spec_claims.clear();
    let decoded =
        decode::<PubsubJwtClaims>(token, &key, &validation).map_err(|_| "invalid_jwt_signature")?;
    let claims = decoded.claims;
    if !GOOGLE_ISSUERS.iter().any(|iss| *iss == claims.iss) {
        return Err("issuer_mismatch");
    }
    if !audience_matches(&claims.aud, expected_audience) {
        return Err("audience_mismatch");
    }
    let now_secs = now.as_second();
    let skew = ID_TOKEN_CLOCK_SKEW_SECS as i64;
    if claims.exp < now_secs.saturating_sub(skew) {
        return Err("token_expired");
    }
    if let Some(nbf) = claims.nbf
        && nbf > now_secs.saturating_add(skew)
    {
        return Err("token_not_yet_valid");
    }
    if claims.email_verified != Some(true) {
        return Err("email_not_verified");
    }
    let Some(email) = claims.email.as_deref() else {
        return Err("email_missing");
    };
    if !email.eq_ignore_ascii_case(expected_service_account) {
        return Err("service_account_mismatch");
    }
    Ok(())
}

fn verify_pubsub_jwt(
    token: &str,
    expected_audience: &str,
    expected_service_account: &str,
    now: Timestamp,
    meter: &CallMeter,
    cache: &Arc<Mutex<Option<CachedJwks>>>,
) -> Result<(), (u16, &'static str)> {
    let jwks = fetch_jwks_cached(cache, meter, false).map_err(|_| (502, "jwks_unavailable"))?;
    match verify_pubsub_jwt_with_jwks(
        token,
        expected_audience,
        expected_service_account,
        now,
        &jwks,
    ) {
        Ok(()) => Ok(()),
        Err("signing_key_missing") => {
            let fresh =
                fetch_jwks_cached(cache, meter, true).map_err(|_| (502, "jwks_unavailable"))?;
            verify_pubsub_jwt_with_jwks(
                token,
                expected_audience,
                expected_service_account,
                now,
                &fresh,
            )
            .map_err(|reason| (401, reason))
        }
        Err(reason) => Err((401, reason)),
    }
}

fn expected_audience(
    home: &Home,
    kind: HomeKind,
    slug: &ProjectSlug,
    domain: &str,
    configured: Option<&str>,
) -> Result<String, (u16, String)> {
    if let Some(aud) = configured {
        return Ok(aud.to_owned());
    }
    let global = Configuration::load_global(home)
        .map_err(|_| (500, "cannot read ingress configuration\n".to_owned()))?;
    let ingress = global
        .ingress()
        .map_err(|_| (500, "cannot read ingress configuration\n".to_owned()))?;
    let Some(base) = ingress.url else {
        return Err((
            500,
            "google-pubsub source requires ingress.url or explicit audience\n".to_owned(),
        ));
    };
    Ok(format!(
        "{}/hooks/inbound/{}/{}/{}",
        base.trim_end_matches('/'),
        kind.as_str(),
        slug,
        domain
    ))
}

fn handle_pubsub_request(
    home: &Home,
    computer: &str,
    request: &mut Request,
    now: Timestamp,
    meter: &CallMeter,
    jwks_cache: &Arc<Mutex<Option<CachedJwks>>>,
) -> (u16, String) {
    let Some((kind, slug, domain)) = route(request.url()) else {
        return (404, "endpoint absent\n".into());
    };
    let declaring = match declaring(home, kind, slug.clone()) {
        Ok(d) => d,
        Err(resp) => return resp,
    };
    let label = declaring.label();
    let fail_config = || (500, format!("{label}: cannot read webhook configuration\n"));
    let sources = match declaring.sources.webhooks() {
        Ok(s) => s,
        Err(_) => return fail_config(),
    };
    let Some(source) = sources.get(&domain) else {
        return (404, "endpoint absent\n".into());
    };
    if source.protocol().ok() != Some(WebhookProtocol::GooglePubsub) {
        return (404, "endpoint absent\n".into());
    }
    match declaring.transport.events_active(home) {
        Ok(true) => {}
        Ok(false) => {
            return (
                404,
                "source requires `runner.runtime` or receive-only ingress\n".into(),
            );
        }
        Err(_) => return fail_config(),
    }
    if request.method() != &Method::Post {
        return (405, "POST required; no handshake\n".into());
    }
    let Some(service_account) = source.service_account() else {
        return fail_config();
    };
    let audience = match expected_audience(home, kind, &slug, &domain, source.audience()) {
        Ok(aud) => aud,
        Err(resp) => return resp,
    };
    let Some(auth) = header(request, "Authorization") else {
        return (401, "bearer token required\n".into());
    };
    let Some(token) = auth
        .strip_prefix("Bearer ")
        .or_else(|| auth.strip_prefix("bearer "))
        .map(str::trim)
        .filter(|t| !t.is_empty())
    else {
        return (401, "bearer token required\n".into());
    };
    if let Err((status, reason)) =
        verify_pubsub_jwt(token, &audience, service_account, now, meter, jwks_cache)
    {
        tracing::warn!(
            event = "pubsub_jwt_rejected",
            home = %label,
            domain = %domain,
            status,
            reason,
            "rejected Google Pub/Sub push JWT"
        );
        return (status, "unauthorized\n".into());
    }
    let bytes = match read_bounded_body(
        request.body_length(),
        request.as_reader(),
        MAX_PUBSUB_BODY_BYTES,
    ) {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let Ok(envelope) = serde_json::from_slice::<PubsubEnvelope>(&bytes) else {
        return (400, "malformed pubsub push body\n".into());
    };
    let message_id = envelope.message.message_id.trim();
    if message_id.is_empty() {
        return (400, "missing pubsub messageId\n".into());
    }
    let Ok(decoded_bytes) = base64::engine::general_purpose::STANDARD
        .decode(envelope.message.data.trim())
        .or_else(|_| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(envelope.message.data.trim())
        })
        .or_else(|_| {
            base64::engine::general_purpose::URL_SAFE.decode(envelope.message.data.trim())
        })
    else {
        return (400, "invalid base64 pubsub data\n".into());
    };
    let Ok(push_payload) = serde_json::from_slice::<GmailPushPayload>(&decoded_bytes) else {
        return (400, "malformed gmail push payload\n".into());
    };
    let address = push_payload.email_address.trim();
    if address.is_empty() {
        return (400, "missing emailAddress in push payload\n".into());
    }

    // For company homes, map the pushed mailbox address against declared
    // enabled `inboxes.<key>` here so raw email addresses and pushed historyId
    // values never enter the cluster event stream or logs.
    if kind != HomeKind::Company {
        return (
            400,
            "google-pubsub mailbox intake requires a company home\n".into(),
        );
    }
    let inboxes = match declaring.sources.inboxes() {
        Ok(list) => list,
        Err(_) => return fail_config(),
    };
    let matched = inboxes
        .iter()
        .find(|inbox| inbox.webhook == domain && inbox.address.eq_ignore_ascii_case(address));
    let Some(inbox) = matched else {
        tracing::warn!(
            event = "pubsub_inbox_unmatched",
            company = %slug,
            domain = %domain,
            "ignoring Pub/Sub push for unconfigured mailbox address"
        );
        return (202, "accepted\n".into());
    };
    if !inbox.enabled {
        tracing::warn!(
            event = "pubsub_inbox_disabled",
            company = %slug,
            domain = %domain,
            inbox = %inbox.key,
            "ignoring Pub/Sub push for disabled company inbox"
        );
        return (202, "accepted\n".into());
    }

    // Claim strictly on `message.messageId` so retries with changing
    // `deliveryAttempt` stay idempotent.
    let claim = occurrence_id(&[
        &domain,
        WebhookProtocol::GooglePubsub.as_str(),
        kind.as_str(),
        slug.as_str(),
        message_id,
        "0",
    ]);
    let subject_str = format!(
        "{domain}:{}:{}/{}",
        kind.as_str(),
        slug,
        crate::keyed::encode(inbox.key.as_str())
    );
    let mut data = Map::new();
    data.insert("inbox".into(), Value::String(inbox.key.as_str().to_owned()));
    let extensions = BTreeMap::from([(
        "inbound_verify".into(),
        WebhookProtocol::GooglePubsub.as_str().into(),
    )]);
    let event = match (|| -> Result<EventEnvelope, crate::events::EnvelopeError> {
        Ok(EventEnvelope {
            id: claim.clone(),
            event_type: format!("{domain}.mailbox_changed"),
            source: computer.into(),
            subject: EventRef::new(ReferenceKind::InboundSource, &subject_str)?,
            time: now.try_into()?,
            data,
            home: declaring.origin(),
            home_owner: declaring.owner(),
            related: Vec::new(),
            causationid: None,
            extensions,
        })
    })() {
        Ok(ev) => ev,
        Err(error) => {
            tracing::warn!(event = "pubsub_envelope_invalid", error = %error);
            return (400, "invalid event envelope\n".into());
        }
    };

    let result = (|| -> Result<(), crate::transport::TransportError> {
        let writing = home.opened(instrukt_core::home::Opening::Write);
        declaring.require_current(&writing)?;
        crate::transport::EventTransport::from_config(&declaring.transport)?
            .publish_claimed(&event, &claim)?;
        Ok(())
    })();
    match result {
        Ok(()) => (202, "accepted\n".into()),
        Err(error) => {
            tracing::warn!(event = "pubsub_relay_failed", error = %error);
            (502, "cluster publication failed; retry delivery\n".into())
        }
    }
}
