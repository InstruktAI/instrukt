//! Protocol exchange tests for `teams-protocol` using generated ephemeral RSA
//! signing material and a controlled single-attempt HTTP boundary.

use std::collections::VecDeque;
use std::error::Error;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use aws_lc_rs::encoding::{AsDer, Pkcs8V1Der};
use aws_lc_rs::rsa::{KeyPair, KeySize};
use aws_lc_rs::signature::KeyPair as _;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use http::HeaderMap;
use http::header::{AUTHORIZATION, CONTENT_TYPE, LOCATION};
use jiff::{SignedDuration, Timestamp};
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, encode};
use serde::Serialize;
use serde_json::{Value, json};
use teams_protocol::{
    ActivityAttachment, BOT_CONNECTOR_ISSUER, BOT_OPENID_CONFIG_URL, BotCredentials,
    BotTokenVerifier, Clock, ConnectedGroupClaim, ConnectorClient, ConversationShape, GraphClient,
    HttpRequest, HttpResponse, HttpTransport, MSTEAMS_ENDORSEMENT, OutboundPayload, ProtocolError,
    RequestKind, SharePointClient, SiteReaderCredentials, TokenAudience, TokenProvider,
    TransportError, VerifiedActivity, parse_connected_group_claim, strip_bot_mentions_html,
    verify_activity,
};
use tokio::sync::Notify;
use url::Url;

type TestResult = Result<(), Box<dyn Error>>;

const TENANT_ID: &str = "11111111-2222-3333-4444-555555555555";
const BOT_APP_ID: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
const READER_APP_ID: &str = "99999999-8888-7777-6666-555555555555";
const SERVICE_URL: &str = "https://smba.trafficmanager.net/emea";

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct EphemeralRsa {
    pkcs8_pem: String,
    n_b64: String,
    e_b64: String,
}

impl EphemeralRsa {
    fn generate() -> Result<Self, Box<dyn Error>> {
        let kp = KeyPair::generate(KeySize::Rsa2048).map_err(|_| "generate ephemeral RSA-2048")?;
        let der: Pkcs8V1Der<'static> = kp.as_der().map_err(|_| "marshal PKCS#8")?;
        let b64 = STANDARD.encode(der.as_ref());
        let mut pem = String::from("-----BEGIN PRIVATE KEY-----\n");
        for chunk in b64.as_bytes().chunks(64) {
            pem.push_str(std::str::from_utf8(chunk)?);
            pem.push('\n');
        }
        pem.push_str("-----END PRIVATE KEY-----\n");
        let pub_key = kp.public_key();
        let n_b64 = URL_SAFE_NO_PAD.encode(pub_key.modulus().big_endian_without_leading_zero());
        let e_b64 = URL_SAFE_NO_PAD.encode(pub_key.exponent().big_endian_without_leading_zero());
        Ok(Self {
            pkcs8_pem: pem,
            n_b64,
            e_b64,
        })
    }

    fn encoding_key(&self) -> Result<EncodingKey, Box<dyn Error>> {
        Ok(EncodingKey::from_rsa_pem(self.pkcs8_pem.as_bytes())?)
    }

    fn decoding_key(&self) -> Result<DecodingKey, Box<dyn Error>> {
        Ok(DecodingKey::from_rsa_components(&self.n_b64, &self.e_b64)?)
    }

    fn jwk(&self, kid: &str, endorsements: &[&str]) -> Value {
        json!({
            "kty": "RSA",
            "use": "sig",
            "alg": "RS256",
            "kid": kid,
            "n": self.n_b64,
            "e": self.e_b64,
            "endorsements": endorsements,
        })
    }
}

#[derive(Serialize)]
struct BotJwtClaims<'a> {
    iss: &'a str,
    aud: &'a str,
    exp: i64,
    nbf: i64,
    iat: i64,
    serviceurl: &'a str,
}

fn sign_bot_jwt(
    key: &EphemeralRsa,
    kid: &str,
    aud: &str,
    service_url: &str,
    now: Timestamp,
) -> Result<String, Box<dyn Error>> {
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some(kid.to_owned());
    let claims = BotJwtClaims {
        iss: BOT_CONNECTOR_ISSUER,
        aud,
        exp: now.as_second() + 3600,
        nbf: now.as_second() - 60,
        iat: now.as_second(),
        serviceurl: service_url,
    };
    Ok(encode(&header, &claims, &key.encoding_key()?)?)
}

struct RecordedRequest {
    kind: RequestKind,
    url: String,
    has_authorization: bool,
    body: Option<Vec<u8>>,
}

type Responder = Box<dyn Fn(&HttpRequest) -> Result<HttpResponse, TransportError> + Send + Sync>;

struct ScriptedTransport {
    recorded: Mutex<Vec<RecordedRequest>>,
    responses: Mutex<VecDeque<Responder>>,
}

impl ScriptedTransport {
    fn new(responders: Vec<Responder>) -> Arc<Self> {
        Arc::new(Self {
            recorded: Mutex::new(Vec::new()),
            responses: Mutex::new(responders.into()),
        })
    }

    fn requests(&self) -> Vec<RecordedRequest> {
        std::mem::take(&mut *lock(&self.recorded))
    }
}

#[async_trait]
impl HttpTransport for ScriptedTransport {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
        lock(&self.recorded).push(RecordedRequest {
            kind: request.kind,
            url: request.url.as_str().to_owned(),
            has_authorization: request.headers.contains_key(AUTHORIZATION),
            body: request.body.clone(),
        });
        let Some(next) = lock(&self.responses).pop_front() else {
            return Err(TransportError::Rejected("unexpected extra HTTP request"));
        };
        next(&request)
    }
}

struct BlockingFirstRequestTransport {
    first_entered: Arc<Notify>,
    release_first: Arc<Notify>,
    remaining: Mutex<VecDeque<Responder>>,
    blocked_once: Mutex<bool>,
}

#[async_trait]
impl HttpTransport for BlockingFirstRequestTransport {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
        let should_block = {
            let mut flag = lock(&self.blocked_once);
            if !*flag {
                *flag = true;
                true
            } else {
                false
            }
        };
        if should_block {
            self.first_entered.notify_waiters();
            self.release_first.notified().await;
            return Err(TransportError::Timeout);
        }
        let Some(next) = lock(&self.remaining).pop_front() else {
            return Err(TransportError::Rejected("unexpected extra HTTP request"));
        };
        next(&request)
    }
}

fn json_ok(value: Value) -> Responder {
    Box::new(move |_| {
        Ok(HttpResponse {
            status: 200,
            headers: HeaderMap::new(),
            body: serde_json::to_vec(&value).unwrap_or_default(),
        })
    })
}

fn openid_response() -> Responder {
    json_ok(json!({
        "issuer": BOT_CONNECTOR_ISSUER,
        "jwks_uri": "https://login.botframework.com/v1/.well-known/keys"
    }))
}

fn token_ok(access_token: &'static str, expires_in: u64) -> Responder {
    Box::new(move |_| {
        let mut headers = HeaderMap::new();
        headers.insert(
            CONTENT_TYPE,
            http::HeaderValue::from_static("application/json"),
        );
        Ok(HttpResponse {
            status: 200,
            headers,
            body: serde_json::to_vec(&json!({
                "token_type": "Bearer",
                "access_token": access_token,
                "expires_in": expires_in,
            }))
            .unwrap_or_default(),
        })
    })
}

fn movable_clock(start: Timestamp) -> (Arc<Mutex<Timestamp>>, Clock) {
    let cell = Arc::new(Mutex::new(start));
    let reader = Arc::clone(&cell);
    let clock: Clock = Arc::new(move || *lock(&reader));
    (cell, clock)
}

fn sample_bot_creds() -> Result<BotCredentials, Box<dyn Error>> {
    Ok(BotCredentials::new(
        TENANT_ID.into(),
        BOT_APP_ID.into(),
        "bot-secret-value".into(),
        1,
    )?)
}

#[tokio::test]
async fn bot_verifier_rejects_wrong_audience() -> TestResult {
    let start: Timestamp = "2026-12-16T12:00:00Z".parse()?;
    let (_, clock) = movable_clock(start);
    let key1 = EphemeralRsa::generate()?;
    let jwks = json!({ "keys": [key1.jwk("k1", &[MSTEAMS_ENDORSEMENT])] });
    let transport = ScriptedTransport::new(vec![openid_response(), json_ok(jwks)]);
    let verifier = BotTokenVerifier::new(transport, clock);
    let expected_url = Url::parse(SERVICE_URL)?;

    let wrong_aud = sign_bot_jwt(&key1, "k1", "other-app", SERVICE_URL, start)?;
    assert!(matches!(
        verifier
            .verify_bearer(&format!("Bearer {wrong_aud}"), BOT_APP_ID, &expected_url)
            .await,
        Err(ProtocolError::AuthFailed("audience mismatch"))
    ));
    Ok(())
}

#[tokio::test]
async fn bot_verifier_rejects_missing_msteams_endorsement() -> TestResult {
    let start: Timestamp = "2026-12-16T12:00:00Z".parse()?;
    let (_, clock) = movable_clock(start);
    let unendorsed = EphemeralRsa::generate()?;
    let jwks = json!({ "keys": [unendorsed.jwk("k-no-teams", &["webchat"])] });
    let transport = ScriptedTransport::new(vec![openid_response(), json_ok(jwks)]);
    let verifier = BotTokenVerifier::new(transport, clock);
    let expected_url = Url::parse(SERVICE_URL)?;

    let no_endorse = sign_bot_jwt(&unendorsed, "k-no-teams", BOT_APP_ID, SERVICE_URL, start)?;
    assert!(matches!(
        verifier
            .verify_bearer(&format!("Bearer {no_endorse}"), BOT_APP_ID, &expected_url)
            .await,
        Err(ProtocolError::AuthFailed(
            "signing key lacks msteams endorsement"
        ))
    ));
    Ok(())
}

#[tokio::test]
async fn bot_verifier_rejects_mismatched_service_url() -> TestResult {
    let start: Timestamp = "2026-12-16T12:00:00Z".parse()?;
    let (_, clock) = movable_clock(start);
    let key1 = EphemeralRsa::generate()?;
    let jwks = json!({ "keys": [key1.jwk("k1", &[MSTEAMS_ENDORSEMENT])] });
    let transport = ScriptedTransport::new(vec![openid_response(), json_ok(jwks)]);
    let verifier = BotTokenVerifier::new(transport, clock);
    let expected_url = Url::parse(SERVICE_URL)?;

    let wrong_svc = sign_bot_jwt(
        &key1,
        "k1",
        BOT_APP_ID,
        "https://smba.trafficmanager.net/amer",
        start,
    )?;
    assert!(matches!(
        verifier
            .verify_bearer(&format!("Bearer {wrong_svc}"), BOT_APP_ID, &expected_url)
            .await,
        Err(ProtocolError::AuthFailed("serviceUrl claim mismatch"))
    ));
    Ok(())
}

#[tokio::test]
async fn bot_verifier_rejects_expired_token() -> TestResult {
    let start: Timestamp = "2026-12-16T12:00:00Z".parse()?;
    let (_, clock) = movable_clock(start);
    let key1 = EphemeralRsa::generate()?;
    let jwks = json!({ "keys": [key1.jwk("k1", &[MSTEAMS_ENDORSEMENT])] });
    let transport = ScriptedTransport::new(vec![openid_response(), json_ok(jwks)]);
    let verifier = BotTokenVerifier::new(transport, clock);
    let expected_url = Url::parse(SERVICE_URL)?;

    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("k1".to_owned());
    let claims = json!({
        "iss": BOT_CONNECTOR_ISSUER,
        "aud": BOT_APP_ID,
        "exp": start.as_second() - 300,
        "nbf": start.as_second() - 600,
        "iat": start.as_second() - 600,
        "serviceurl": SERVICE_URL,
    });
    let expired = encode(&header, &claims, &key1.encoding_key()?)?;
    assert!(matches!(
        verifier
            .verify_bearer(&format!("Bearer {expired}"), BOT_APP_ID, &expected_url)
            .await,
        Err(ProtocolError::AuthFailed("token expired"))
    ));
    Ok(())
}

#[tokio::test]
async fn bot_verifier_rejects_future_nbf_beyond_clock_skew() -> TestResult {
    let start: Timestamp = "2026-12-16T12:00:00Z".parse()?;
    let (_, clock) = movable_clock(start);
    let key1 = EphemeralRsa::generate()?;
    let jwks = json!({ "keys": [key1.jwk("k1", &[MSTEAMS_ENDORSEMENT])] });
    let transport = ScriptedTransport::new(vec![openid_response(), json_ok(jwks)]);
    let verifier = BotTokenVerifier::new(transport, clock);
    let expected_url = Url::parse(SERVICE_URL)?;

    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("k1".to_owned());
    let claims = json!({
        "iss": BOT_CONNECTOR_ISSUER,
        "aud": BOT_APP_ID,
        "exp": start.as_second() + 3600,
        "nbf": start.as_second() + 301,
        "iat": start.as_second(),
        "serviceurl": SERVICE_URL,
    });
    let immature = encode(&header, &claims, &key1.encoding_key()?)?;
    assert!(matches!(
        verifier
            .verify_bearer(&format!("Bearer {immature}"), BOT_APP_ID, &expected_url)
            .await,
        Err(ProtocolError::AuthFailed("token not yet valid"))
    ));
    Ok(())
}

#[tokio::test]
async fn bot_verifier_rejects_malformed_nbf_claim() -> TestResult {
    let start: Timestamp = "2026-12-16T12:00:00Z".parse()?;
    let (_, clock) = movable_clock(start);
    let key1 = EphemeralRsa::generate()?;
    let jwks = json!({ "keys": [key1.jwk("k1", &[MSTEAMS_ENDORSEMENT])] });
    let transport = ScriptedTransport::new(vec![openid_response(), json_ok(jwks)]);
    let verifier = BotTokenVerifier::new(transport, clock);
    let expected_url = Url::parse(SERVICE_URL)?;

    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("k1".to_owned());
    let claims = json!({
        "iss": BOT_CONNECTOR_ISSUER,
        "aud": BOT_APP_ID,
        "exp": start.as_second() + 3600,
        "nbf": "9999999999",
        "iat": start.as_second(),
        "serviceurl": SERVICE_URL,
    });
    let malformed = encode(&header, &claims, &key1.encoding_key()?)?;
    assert!(matches!(
        verifier
            .verify_bearer(&format!("Bearer {malformed}"), BOT_APP_ID, &expected_url)
            .await,
        Err(ProtocolError::AuthFailed("invalid JWT signature or issuer"))
    ));
    Ok(())
}

#[tokio::test]
async fn bot_verifier_rotates_jwks_after_ttl_and_drops_stale_keys() -> TestResult {
    let start: Timestamp = "2026-12-16T12:00:00Z".parse()?;
    let (clock_cell, clock) = movable_clock(start);
    let key1 = EphemeralRsa::generate()?;
    let key2 = EphemeralRsa::generate()?;
    let jwks1 = json!({ "keys": [key1.jwk("k1", &[MSTEAMS_ENDORSEMENT])] });
    let jwks2 = json!({ "keys": [key2.jwk("k2", &[MSTEAMS_ENDORSEMENT])] });

    let transport = ScriptedTransport::new(vec![
        openid_response(),
        json_ok(jwks1),
        openid_response(),
        json_ok(jwks2),
    ]);
    let verifier = BotTokenVerifier::new(transport.clone(), clock);
    let expected_url = Url::parse(SERVICE_URL)?;

    let valid_k1 = sign_bot_jwt(&key1, "k1", BOT_APP_ID, SERVICE_URL, start)?;
    let verified = verifier
        .verify_bearer(&format!("Bearer {valid_k1}"), BOT_APP_ID, &expected_url)
        .await?;
    assert_eq!(verified.audience(), BOT_APP_ID);

    // Advance past 24h JWKS TTL so rotation replaces k1 with k2.
    let later = start + SignedDuration::from_hours(25);
    *lock(&clock_cell) = later;
    let valid_k2 = sign_bot_jwt(&key2, "k2", BOT_APP_ID, SERVICE_URL, later)?;
    let verified2 = verifier
        .verify_bearer(&format!("Bearer {valid_k2}"), BOT_APP_ID, &expected_url)
        .await?;
    assert_eq!(verified2.audience(), BOT_APP_ID);

    let stale_k1 = sign_bot_jwt(&key1, "k1", BOT_APP_ID, SERVICE_URL, later)?;
    assert!(matches!(
        verifier
            .verify_bearer(&format!("Bearer {stale_k1}"), BOT_APP_ID, &expected_url)
            .await,
        Err(ProtocolError::AuthFailed("unknown signing kid"))
    ));

    let reqs = transport.requests();
    assert_eq!(reqs.len(), 4);
    assert_eq!(reqs[0].url, BOT_OPENID_CONFIG_URL);
    Ok(())
}

#[tokio::test]
async fn bot_verifier_recovers_after_cancelled_jwks_refresh() -> TestResult {
    let start: Timestamp = "2026-12-16T12:00:00Z".parse()?;
    let (_, clock) = movable_clock(start);
    let key1 = EphemeralRsa::generate()?;
    let jwks = json!({ "keys": [key1.jwk("k1", &[MSTEAMS_ENDORSEMENT])] });
    let first_entered = Arc::new(Notify::new());
    let release_first = Arc::new(Notify::new());
    let transport = Arc::new(BlockingFirstRequestTransport {
        first_entered: Arc::clone(&first_entered),
        release_first,
        remaining: Mutex::new(vec![openid_response(), json_ok(jwks)].into()),
        blocked_once: Mutex::new(false),
    });
    let verifier = Arc::new(BotTokenVerifier::new(transport, clock));
    let expected_url = Url::parse(SERVICE_URL)?;
    let jwt = sign_bot_jwt(&key1, "k1", BOT_APP_ID, SERVICE_URL, start)?;

    // Start first verification and drop its future while the JWKS fetch is in flight.
    let v1 = Arc::clone(&verifier);
    let auth1 = format!("Bearer {jwt}");
    let url1 = expected_url.clone();
    let handle = tokio::spawn(async move { v1.verify_bearer(&auth1, BOT_APP_ID, &url1).await });
    first_entered.notified().await;
    handle.abort();
    let _ = handle.await;

    // A subsequent verification must clear the cancelled flight and succeed without wedging.
    let verified = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        verifier.verify_bearer(&format!("Bearer {jwt}"), BOT_APP_ID, &expected_url),
    )
    .await??;
    assert_eq!(verified.audience(), BOT_APP_ID);
    Ok(())
}

#[tokio::test]
async fn bot_token_provider_rejects_sharepoint_audience_for_bot_credentials() -> TestResult {
    let start: Timestamp = "2026-12-16T12:00:00Z".parse()?;
    let (_, clock) = movable_clock(start);
    let transport = ScriptedTransport::new(Vec::new());
    let tokens = TokenProvider::new(transport, clock);
    let bot_creds = sample_bot_creds()?;

    assert!(matches!(
        tokens
            .bot_token(
                &bot_creds,
                TokenAudience::SharePointOrigin("contoso.sharepoint.com".into())
            )
            .await,
        Err(ProtocolError::InvalidInput(_))
    ));
    Ok(())
}

#[tokio::test]
async fn sharepoint_client_signs_ps256_assertion_with_pinned_thumbprint() -> TestResult {
    let start: Timestamp = "2026-12-16T12:00:00Z".parse()?;
    let (_, clock) = movable_clock(start);
    let reader_key = EphemeralRsa::generate()?;
    let expected_thumbprint = "pinnedS256ThumbprintValue0123456789abcdef";

    let transport = ScriptedTransport::new(vec![
        token_ok("sp-access-token-1", 3600),
        json_ok(json!({
            "value": [{
                "Id": 7,
                "LoginName": "c:0o.c|federateddirectoryclaimprovider|11111111-2222-3333-4444-555555555555",
                "PrincipalType": 4,
                "IsHiddenInUI": false
            }]
        })),
    ]);
    let tokens = Arc::new(TokenProvider::new(transport.clone(), clock.clone()));
    let sp = SharePointClient::new(transport.clone(), Arc::clone(&tokens));
    let reader_creds = SiteReaderCredentials::new(
        TENANT_ID.into(),
        READER_APP_ID.into(),
        expected_thumbprint.into(),
        reader_key.pkcs8_pem.clone(),
        1,
    )?;

    let page = sp
        .list_site_group_users_page(
            &reader_creds,
            "contoso.sharepoint.com",
            "https://contoso.sharepoint.com/sites/eng",
            5,
            None,
        )
        .await?;
    assert_eq!(page.items.len(), 1);
    assert_eq!(
        parse_connected_group_claim(&page.items[0].login_name),
        Some(ConnectedGroupClaim::Members {
            aad_group_id: TENANT_ID.to_owned()
        })
    );
    assert_eq!(
        parse_connected_group_claim(
            "c:0o.c|federateddirectoryclaimprovider|11111111-2222-3333-4444-555555555555_o"
        ),
        Some(ConnectedGroupClaim::Owners {
            aad_group_id: TENANT_ID.to_owned()
        })
    );

    let reqs = transport.requests();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0].kind, RequestKind::TokenSharePoint);
    let form_body = std::str::from_utf8(reqs[0].body.as_deref().unwrap_or(&[]))?;
    let params: std::collections::HashMap<String, String> =
        url::form_urlencoded::parse(form_body.as_bytes())
            .into_owned()
            .collect();
    assert_eq!(
        params.get("scope").map(String::as_str),
        Some("https://contoso.sharepoint.com/.default")
    );
    let assertion = params
        .get("client_assertion")
        .ok_or("missing client_assertion")?;
    let header = jsonwebtoken::decode_header(assertion)?;
    assert_eq!(header.alg, Algorithm::PS256);
    assert_eq!(header.x5t_s256.as_deref(), Some(expected_thumbprint));

    let mut validation = Validation::new(Algorithm::PS256);
    validation.validate_exp = false;
    validation.validate_nbf = false;
    validation.set_audience(&[format!(
        "https://login.microsoftonline.com/{TENANT_ID}/oauth2/v2.0/token"
    )]);
    validation.set_issuer(&[READER_APP_ID]);
    let decoded = decode::<Value>(assertion, &reader_key.decoding_key()?, &validation)?;
    assert_eq!(decoded.claims["sub"], READER_APP_ID);
    assert!(
        decoded.claims["jti"]
            .as_str()
            .is_some_and(|jti| jti.len() >= 16)
    );
    Ok(())
}

#[tokio::test]
async fn graph_rejects_untrusted_continuation_next_link() -> TestResult {
    let start: Timestamp = "2026-12-16T12:00:00Z".parse()?;
    let (_, clock) = movable_clock(start);
    let creds = sample_bot_creds()?;
    let transport = ScriptedTransport::new(vec![
        token_ok("graph-tok", 3600),
        json_ok(json!({
            "value": [],
            "@odata.nextLink": "https://evil.example/v1.0/chats/c1/messages?$skiptoken=x"
        })),
    ]);
    let tokens = Arc::new(TokenProvider::new(transport.clone(), clock.clone()));
    let graph = GraphClient::new(transport, tokens);

    assert!(matches!(
        graph.list_chat_messages_page(&creds, "c1", 20, None).await,
        Err(ProtocolError::UntrustedOrigin(_))
    ));
    Ok(())
}

#[tokio::test]
async fn drive_download_strips_bearer_on_redirect_and_enforces_byte_cap() -> TestResult {
    let start: Timestamp = "2026-12-16T12:00:00Z".parse()?;
    let (_, clock) = movable_clock(start);
    let creds = sample_bot_creds()?;

    let redirect_resp: Responder = Box::new(|_| {
        let mut headers = HeaderMap::new();
        headers.insert(
            LOCATION,
            http::HeaderValue::from_static(
                "https://contoso.sharepoint.com/_layouts/15/download.aspx?UniqueId=abc&tempauth=secret",
            ),
        );
        Ok(HttpResponse {
            status: 302,
            headers,
            body: Vec::new(),
        })
    });
    let storage_ok: Responder = Box::new(|req| {
        if req.headers.contains_key(AUTHORIZATION) {
            return Err(TransportError::Rejected("bearer leaked to redirect"));
        }
        Ok(HttpResponse {
            status: 200,
            headers: HeaderMap::new(),
            body: b"hello-bytes".to_vec(),
        })
    });
    let storage_too_large: Responder =
        Box::new(|_| Err(TransportError::BodyTooLarge { max_bytes: 4 }));
    let transport = ScriptedTransport::new(vec![
        token_ok("graph-tok", 3600),
        redirect_resp,
        storage_ok,
        Box::new(|_| {
            let mut headers = HeaderMap::new();
            headers.insert(
                LOCATION,
                http::HeaderValue::from_static("https://contoso.sharepoint.com/download?t=1"),
            );
            Ok(HttpResponse {
                status: 302,
                headers,
                body: Vec::new(),
            })
        }),
        storage_too_large,
    ]);
    let tokens = Arc::new(TokenProvider::new(transport.clone(), clock.clone()));
    let graph = GraphClient::new(transport.clone(), tokens);
    let allowed = vec!["contoso.sharepoint.com".to_owned()];

    let media = graph
        .download_drive_item_content(&creds, "d1", "i1", &allowed, 1024)
        .await?;
    assert_eq!(media.bytes, b"hello-bytes");
    assert!(matches!(
        graph
            .download_drive_item_content(&creds, "d1", "i1", &allowed, 4)
            .await,
        Err(ProtocolError::TooLarge { max_bytes: 4 })
    ));

    let reqs = transport.requests();
    assert!(reqs[1].has_authorization);
    assert!(!reqs[2].has_authorization);
    Ok(())
}

#[tokio::test]
async fn connector_uncertain_post_fails_without_internal_retry() -> TestResult {
    let start: Timestamp = "2026-12-16T12:00:00Z".parse()?;
    let (_, clock) = movable_clock(start);
    let creds = sample_bot_creds()?;
    let transport = ScriptedTransport::new(vec![
        token_ok("bot-tok", 3600),
        Box::new(|_| Err(TransportError::Uncertain)),
    ]);
    let tokens = Arc::new(TokenProvider::new(transport.clone(), clock.clone()));
    let connector = ConnectorClient::new(transport.clone(), tokens);
    let svc = Url::parse(SERVICE_URL)?;

    let err = connector
        .send_chat_message(
            &creds,
            &svc,
            "19:chat@thread.v2",
            &OutboundPayload::PersonalText {
                text: "Answer".into(),
                channel_data: None,
            },
        )
        .await;
    assert!(matches!(err, Err(ProtocolError::UncertainWrite { .. })));
    assert_eq!(transport.requests().len(), 2);
    Ok(())
}

#[tokio::test]
async fn activity_verification_discards_personal_download_url_and_retains_unique_id() -> TestResult
{
    let now: Timestamp = "2026-12-16T12:00:00Z".parse()?;
    let (_, clock) = movable_clock(now);
    let key1 = EphemeralRsa::generate()?;
    let jwks = json!({ "keys": [key1.jwk("k1", &[MSTEAMS_ENDORSEMENT])] });
    let transport = ScriptedTransport::new(vec![openid_response(), json_ok(jwks)]);
    let verifier = BotTokenVerifier::new(transport, clock);
    let svc = Url::parse(SERVICE_URL)?;
    let jwt = sign_bot_jwt(&key1, "k1", BOT_APP_ID, SERVICE_URL, now)?;
    let token = verifier
        .verify_bearer(&format!("Bearer {jwt}"), BOT_APP_ID, &svc)
        .await?;

    let personal_body = serde_json::to_vec(&json!({
        "type": "message",
        "id": "m-personal-1",
        "timestamp": "2026-12-16T11:59:30Z",
        "channelId": "msteams",
        "serviceUrl": SERVICE_URL,
        "from": { "id": "29:user", "name": "Alice", "aadObjectId": "user-oid-1" },
        "recipient": { "id": format!("28:{BOT_APP_ID}"), "name": "Office" },
        "conversation": { "id": "19:personal-chat", "conversationType": "personal", "tenantId": TENANT_ID },
        "text": "Please check &amp; summarize",
        "attachments": [{
            "contentType": "application/vnd.microsoft.teams.file.download.info",
            "name": "budget.pdf",
            "contentUrl": "https://contoso-my.sharepoint.com/personal/alice/Documents/budget.pdf",
            "content": {
                "downloadUrl": "https://contoso-my.sharepoint.com/download?tempauth=MUST_NOT_BE_KEPT",
                "uniqueId": "11111111-1111-1111-1111-111111111111",
                "fileType": "pdf"
            }
        }]
    }))?;

    let verified = verify_activity(&personal_body, &token, TENANT_ID, BOT_APP_ID, now)?;
    let VerifiedActivity::Message(msg) = verified else {
        return Err("expected message activity".into());
    };
    assert_eq!(msg.text(), "Please check & summarize");
    assert!(!msg.bot_mentioned());
    assert_eq!(
        msg.conversation(),
        &ConversationShape::Personal {
            chat_id: "19:personal-chat".into()
        }
    );
    assert_eq!(msg.attachments().len(), 1);
    let ActivityAttachment::PersonalFile(file) = &msg.attachments()[0] else {
        return Err("expected personal file attachment".into());
    };
    assert_eq!(file.name, "budget.pdf");
    assert_eq!(file.unique_id, "11111111-1111-1111-1111-111111111111");
    assert!(file.content_url.is_some());
    Ok(())
}

#[test]
fn html5_mention_stripping_removes_only_bot_at_span_and_preserves_lookalikes() {
    let stripped = strip_bot_mentions_html(
        "<p><at>Office</at> ask Office about <at>Bob</at> &amp; Q4</p>",
        &["<at>Office</at>".into()],
    );
    assert_eq!(stripped, "ask Office about Bob & Q4");
}

#[tokio::test]
async fn find_users_by_mail_follows_continuation_pages() -> TestResult {
    let start: Timestamp = "2026-12-16T12:00:00Z".parse()?;
    let (_, clock) = movable_clock(start);
    let creds = sample_bot_creds()?;
    let transport = ScriptedTransport::new(vec![
        token_ok("graph-tok", 3600),
        json_ok(json!({
            "value": [{
                "id": "11111111-1111-4111-8111-111111111111",
                "userType": "Member",
                "accountEnabled": true,
                "displayName": "Ada One",
                "mail": "ada@example.com"
            }],
            "@odata.nextLink": "https://graph.microsoft.com/v1.0/users?$skiptoken=page2"
        })),
        json_ok(json!({
            "value": [{
                "id": "22222222-2222-4222-8222-222222222222",
                "userType": "Member",
                "accountEnabled": true,
                "displayName": "Ada Two",
                "mail": "ada@example.com"
            }]
        })),
    ]);
    let tokens = Arc::new(TokenProvider::new(transport.clone(), clock.clone()));
    let graph = GraphClient::new(transport, tokens);

    let users = graph.find_users_by_mail(&creds, "ada@example.com").await?;
    assert_eq!(users.len(), 2);
    assert_eq!(users[0].id, "11111111-1111-4111-8111-111111111111");
    assert_eq!(users[1].id, "22222222-2222-4222-8222-222222222222");
    Ok(())
}

#[tokio::test]
async fn find_users_by_mail_refuses_when_continuations_exceed_page_cap() -> TestResult {
    let start: Timestamp = "2026-12-16T12:00:00Z".parse()?;
    let (_, clock) = movable_clock(start);
    let creds = sample_bot_creds()?;
    let mut responses = vec![token_ok("graph-tok", 3600)];
    for page in 0..teams_protocol::MAX_CONTINUATION_PAGES {
        responses.push(json_ok(json!({
            "value": [],
            "@odata.nextLink": format!("https://graph.microsoft.com/v1.0/users?$skiptoken=p{page}")
        })));
    }
    let transport = ScriptedTransport::new(responses);
    let tokens = Arc::new(TokenProvider::new(transport.clone(), clock.clone()));
    let graph = GraphClient::new(transport, tokens);

    assert!(matches!(
        graph.find_users_by_mail(&creds, "ada@example.com").await,
        Err(ProtocolError::Decode { .. })
    ));
    Ok(())
}
