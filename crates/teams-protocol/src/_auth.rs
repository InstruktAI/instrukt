//! Microsoft Bot Connector inbound JWT verification and outbound OAuth2
//! client-credentials / PS256 certificate-assertion token acquisition.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use http::HeaderMap;
use jiff::{SignedDuration, Timestamp};
use jsonwebtoken::jwk::{AlgorithmParameters, Jwk, KeyAlgorithm, PublicKeyUse};
use jsonwebtoken::{
    Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, decode_header, encode,
};
use oauth2::basic::BasicClient;
use oauth2::{
    AuthType, ClientId, ClientSecret, HttpRequest as OAuthHttpRequest,
    HttpResponse as OAuthHttpResponse, Scope, TokenResponse, TokenUrl,
};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, Notify};
use url::Url;
use zeroize::Zeroizing;

use crate::_http::{
    Clock, HttpMethod, HttpRequest, HttpTransport, MAX_DISCOVERY_RESPONSE_BYTES,
    MAX_JSON_RESPONSE_BYTES, ProtocolError, RequestKind, map_http_status, map_transport_error,
    service_urls_match, validate_id, validate_jwks_uri, validate_service_url,
};

/// Fixed Microsoft Bot Framework v1 OpenID discovery endpoint.
pub const BOT_OPENID_CONFIG_URL: &str =
    "https://login.botframework.com/v1/.well-known/openidconfiguration";

/// Fixed Bot Connector token issuer.
pub const BOT_CONNECTOR_ISSUER: &str = "https://api.botframework.com";

/// Required JWK endorsement for Microsoft Teams deliveries.
pub const MSTEAMS_ENDORSEMENT: &str = "msteams";

/// OAuth2 scope for Bot Connector API calls.
pub const BOT_FRAMEWORK_SCOPE: &str = "https://api.botframework.com/.default";

/// OAuth2 scope for Microsoft Graph API calls.
pub const GRAPH_SCOPE: &str = "https://graph.microsoft.com/.default";

/// Allowed clock skew on inbound Bot Connector JWT `nbf`/`exp`.
const JWT_CLOCK_SKEW_SECS: i64 = 300;

/// Maximum lifetime of cached Bot Framework signing keys before forced refresh.
const JWKS_CACHE_TTL: SignedDuration = SignedDuration::from_hours(24);

/// Minimum interval between unknown-`kid` JWKS refreshes to bound key-miss floods.
const UNKNOWN_KID_REFRESH_COOLDOWN: SignedDuration = SignedDuration::from_secs(60);

/// Safety margin before cached outbound access token expiry.
const TOKEN_EXPIRY_MARGIN_SECS: i64 = 60;

/// Short lifetime of a generated Entra PS256 client assertion.
const CLIENT_ASSERTION_LIFETIME_SECS: i64 = 300;

/// Redacted OAuth2 bearer access token. Never leaks its value via `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct AccessToken(Zeroizing<String>);

impl AccessToken {
    pub fn new(token: String) -> Self {
        Self(Zeroizing::new(token))
    }

    pub fn expose(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessToken(<redacted>)")
    }
}

/// Verified claims extracted from an inbound Bot Connector JWT.
/// Carries no bearer material and can only be constructed by
/// [`BotTokenVerifier::verify_bearer`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedBotToken {
    audience: String,
    service_url: Url,
    kid: String,
    issued_at: Option<Timestamp>,
    expires_at: Timestamp,
    _sealed: (),
}

impl VerifiedBotToken {
    pub fn audience(&self) -> &str {
        &self.audience
    }

    pub fn service_url(&self) -> &Url {
        &self.service_url
    }

    pub fn kid(&self) -> &str {
        &self.kid
    }

    pub fn issued_at(&self) -> Option<Timestamp> {
        self.issued_at
    }

    pub fn expires_at(&self) -> Timestamp {
        self.expires_at
    }
}

#[derive(Deserialize)]
struct OpenIdDocument {
    issuer: String,
    jwks_uri: String,
}

#[derive(Deserialize)]
struct RawJwks {
    keys: Vec<serde_json::Value>,
}

#[derive(Clone)]
struct CachedKey {
    decoding: DecodingKey,
    endorsements: Vec<String>,
}

#[derive(Default)]
struct KeyCache {
    keys: HashMap<String, CachedKey>,
    fetched_at: Option<Timestamp>,
    last_unknown_refresh: Option<Timestamp>,
}

/// RAII lease ensuring a cancelled key refresh always clears the in-flight
/// slot and wakes waiting callers.
struct RefreshFlightGuard<'a> {
    slot: &'a std::sync::Mutex<Option<Arc<Notify>>>,
    notify: Arc<Notify>,
}

impl Drop for RefreshFlightGuard<'_> {
    fn drop(&mut self) {
        *self
            .slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        self.notify.notify_waiters();
    }
}

#[derive(Deserialize)]
struct BotJwtClaims {
    iss: String,
    aud: String,
    exp: i64,
    #[serde(default)]
    nbf: Option<i64>,
    #[serde(default)]
    iat: Option<i64>,
    #[serde(rename = "serviceurl")]
    service_url: String,
}

/// Inbound Microsoft Bot Connector JWT verifier with coalesced key refresh,
/// unknown-key rate limiting, and cache expiry.
pub struct BotTokenVerifier {
    transport: Arc<dyn HttpTransport>,
    clock: Clock,
    cache: Mutex<KeyCache>,
    in_flight: std::sync::Mutex<Option<Arc<Notify>>>,
}

impl BotTokenVerifier {
    pub fn new(transport: Arc<dyn HttpTransport>, clock: Clock) -> Self {
        Self {
            transport,
            clock,
            cache: Mutex::new(KeyCache::default()),
            in_flight: std::sync::Mutex::new(None),
        }
    }

    fn claim_refresh_flight(&self) -> Result<Arc<Notify>, Arc<Notify>> {
        let mut slot = self
            .in_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(existing) = slot.as_ref() {
            return Err(Arc::clone(existing));
        }
        let notify = Arc::new(Notify::new());
        *slot = Some(Arc::clone(&notify));
        Ok(notify)
    }

    /// Verify `authorization` (`Bearer <jwt>`) for `expected_app_id` and
    /// `expected_service_url` under Microsoft's Teams Bot Connector profile.
    pub async fn verify_bearer(
        &self,
        authorization: &str,
        expected_app_id: &str,
        expected_service_url: &Url,
    ) -> Result<VerifiedBotToken, ProtocolError> {
        let expected_app_id = validate_id(expected_app_id, "bot app id")?;
        let token = authorization
            .strip_prefix("Bearer ")
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .ok_or(ProtocolError::AuthFailed("missing Bearer token"))?;

        let header =
            decode_header(token).map_err(|_| ProtocolError::AuthFailed("malformed JWT header"))?;
        if header.alg != Algorithm::RS256 {
            return Err(ProtocolError::AuthFailed("unsupported JWT algorithm"));
        }
        let kid = header
            .kid
            .as_deref()
            .filter(|k| !k.trim().is_empty())
            .ok_or(ProtocolError::AuthFailed("missing signing kid"))?
            .to_owned();

        let key = self.resolve_key(&kid).await?;
        if !key.endorsements.iter().any(|e| e == MSTEAMS_ENDORSEMENT) {
            return Err(ProtocolError::AuthFailed(
                "signing key lacks msteams endorsement",
            ));
        }

        // Disable jsonwebtoken's wall-clock checks so we evaluate `nbf`/`exp`
        // strictly against the injected deterministic `Clock`.
        let mut validation = Validation::new(Algorithm::RS256);
        validation.validate_exp = false;
        validation.validate_nbf = false;
        validation.validate_aud = false;
        validation.set_issuer(&[BOT_CONNECTOR_ISSUER]);

        let data = decode::<BotJwtClaims>(token, &key.decoding, &validation)
            .map_err(|_| ProtocolError::AuthFailed("invalid JWT signature or issuer"))?;
        let claims = data.claims;

        if claims.iss != BOT_CONNECTOR_ISSUER {
            return Err(ProtocolError::AuthFailed("issuer mismatch"));
        }
        if claims.aud != expected_app_id {
            return Err(ProtocolError::AuthFailed("audience mismatch"));
        }
        let now = (self.clock)();
        let now_sec = now.as_second();
        if claims.exp + JWT_CLOCK_SKEW_SECS <= now_sec {
            return Err(ProtocolError::AuthFailed("token expired"));
        }
        if let Some(nbf) = claims.nbf
            && nbf - JWT_CLOCK_SKEW_SECS > now_sec
        {
            return Err(ProtocolError::AuthFailed("token not yet valid"));
        }
        let token_service_url = validate_service_url(&claims.service_url)?;
        if !service_urls_match(&token_service_url, expected_service_url) {
            return Err(ProtocolError::AuthFailed("serviceUrl claim mismatch"));
        }
        let expires_at = Timestamp::from_second(claims.exp)
            .map_err(|_| ProtocolError::AuthFailed("invalid exp timestamp"))?;
        let issued_at = claims.iat.and_then(|s| Timestamp::from_second(s).ok());

        Ok(VerifiedBotToken {
            audience: claims.aud,
            service_url: token_service_url,
            kid,
            issued_at,
            expires_at,
            _sealed: (),
        })
    }

    async fn resolve_key(&self, kid: &str) -> Result<CachedKey, ProtocolError> {
        let now = (self.clock)();
        let refresh_for_unknown = {
            let cache = self.cache.lock().await;
            let fresh = cache
                .fetched_at
                .is_some_and(|at| now.duration_since(at) < JWKS_CACHE_TTL);
            if fresh {
                if let Some(key) = cache.keys.get(kid) {
                    return Ok(key.clone());
                }
                // Unknown kid on fresh cache: rate-limit refreshes against both
                // the most recent successful fetch and any recent unknown-kid
                // attempt.
                let recently_refreshed = cache
                    .fetched_at
                    .is_some_and(|at| now.duration_since(at) < UNKNOWN_KID_REFRESH_COOLDOWN)
                    || cache
                        .last_unknown_refresh
                        .is_some_and(|at| now.duration_since(at) < UNKNOWN_KID_REFRESH_COOLDOWN);
                if recently_refreshed {
                    return Err(ProtocolError::AuthFailed("unknown signing kid"));
                }
                Some(true)
            } else {
                Some(false)
            }
        };

        if let Some(for_unknown_kid) = refresh_for_unknown {
            self.refresh_keys(for_unknown_kid).await?;
        }

        let now_after = (self.clock)();
        let cache = self.cache.lock().await;
        let fresh = cache
            .fetched_at
            .is_some_and(|at| now_after.duration_since(at) < JWKS_CACHE_TTL);
        if !fresh {
            return Err(ProtocolError::AuthFailed("signing keys expired"));
        }
        cache
            .keys
            .get(kid)
            .cloned()
            .ok_or(ProtocolError::AuthFailed("unknown signing kid"))
    }

    async fn refresh_keys(&self, for_unknown_kid: bool) -> Result<(), ProtocolError> {
        let notify = loop {
            match self.claim_refresh_flight() {
                Ok(notify) => break notify,
                Err(existing) => {
                    let notified = existing.notified();
                    notified.await;
                    let now = (self.clock)();
                    let cache = self.cache.lock().await;
                    if cache
                        .fetched_at
                        .is_some_and(|at| now.duration_since(at) < JWKS_CACHE_TTL)
                    {
                        return Ok(());
                    }
                }
            }
        };
        let _flight_guard = RefreshFlightGuard {
            slot: &self.in_flight,
            notify,
        };

        let outcome = self.fetch_fresh_keys().await;
        let now = (self.clock)();
        {
            let mut cache = self.cache.lock().await;
            match &outcome {
                Ok(keys) => {
                    cache.keys = keys.clone();
                    cache.fetched_at = Some(now);
                    if for_unknown_kid {
                        cache.last_unknown_refresh = Some(now);
                    }
                }
                Err(_) => {
                    if for_unknown_kid {
                        cache.last_unknown_refresh = Some(now);
                    }
                }
            }
        }
        outcome.map(|_| ())
    }

    async fn fetch_fresh_keys(&self) -> Result<HashMap<String, CachedKey>, ProtocolError> {
        let discovery_url = Url::parse(BOT_OPENID_CONFIG_URL)
            .map_err(|_| ProtocolError::InvalidConfig("bot discovery URL"))?;
        let discovery_resp = self
            .transport
            .send(HttpRequest {
                kind: RequestKind::Discovery,
                method: HttpMethod::Get,
                url: discovery_url,
                headers: HeaderMap::new(),
                body: None,
                max_response_bytes: MAX_DISCOVERY_RESPONSE_BYTES,
            })
            .await
            .map_err(|e| map_transport_error(RequestKind::Discovery, e))?;
        if discovery_resp.status != 200 {
            return Err(map_http_status(
                RequestKind::Discovery,
                discovery_resp.status,
                &discovery_resp.headers,
                (self.clock)(),
            ));
        }
        let doc: OpenIdDocument =
            serde_json::from_slice(&discovery_resp.body).map_err(|_| ProtocolError::Decode {
                operation: RequestKind::Discovery.as_str(),
            })?;
        if doc.issuer != BOT_CONNECTOR_ISSUER {
            return Err(ProtocolError::AuthFailed("unexpected discovery issuer"));
        }
        let jwks_url = validate_jwks_uri(&doc.jwks_uri)?;

        let jwks_resp = self
            .transport
            .send(HttpRequest {
                kind: RequestKind::Jwks,
                method: HttpMethod::Get,
                url: jwks_url,
                headers: HeaderMap::new(),
                body: None,
                max_response_bytes: MAX_DISCOVERY_RESPONSE_BYTES,
            })
            .await
            .map_err(|e| map_transport_error(RequestKind::Jwks, e))?;
        if jwks_resp.status != 200 {
            return Err(map_http_status(
                RequestKind::Jwks,
                jwks_resp.status,
                &jwks_resp.headers,
                (self.clock)(),
            ));
        }
        parse_bot_jwks(&jwks_resp.body)
    }
}

fn parse_bot_jwks(body: &[u8]) -> Result<HashMap<String, CachedKey>, ProtocolError> {
    let raw: RawJwks = serde_json::from_slice(body).map_err(|_| ProtocolError::Decode {
        operation: RequestKind::Jwks.as_str(),
    })?;
    let mut keys = HashMap::new();
    let mut duplicate_kids = Vec::new();
    for entry in raw.keys {
        let endorsements: Vec<String> = entry
            .get("endorsements")
            .and_then(serde_json::Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let Ok(jwk) = serde_json::from_value::<Jwk>(entry) else {
            continue;
        };
        let Some(kid) = jwk
            .common
            .key_id
            .as_deref()
            .filter(|k| !k.trim().is_empty())
            .map(str::to_owned)
        else {
            continue;
        };
        if let Some(use_) = &jwk.common.public_key_use
            && *use_ != PublicKeyUse::Signature
        {
            continue;
        }
        if let Some(alg) = jwk.common.key_algorithm
            && alg != KeyAlgorithm::RS256
        {
            continue;
        }
        let AlgorithmParameters::RSA(_) = &jwk.algorithm else {
            continue;
        };
        let Ok(decoding) = DecodingKey::from_jwk(&jwk) else {
            continue;
        };
        if keys.contains_key(&kid) {
            duplicate_kids.push(kid);
            continue;
        }
        keys.insert(
            kid,
            CachedKey {
                decoding,
                endorsements,
            },
        );
    }
    // Unique signing kid requirement: remove any ambiguous duplicated kid.
    for dup in duplicate_kids {
        keys.remove(&dup);
    }
    Ok(keys)
}

/// Outbound OAuth2 token audience.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TokenAudience {
    BotFramework,
    Graph,
    SharePointOrigin(String),
}

impl TokenAudience {
    fn scope_string(&self) -> Result<String, ProtocolError> {
        match self {
            Self::BotFramework => Ok(BOT_FRAMEWORK_SCOPE.to_owned()),
            Self::Graph => Ok(GRAPH_SCOPE.to_owned()),
            Self::SharePointOrigin(host) => {
                let lower = host.trim().to_ascii_lowercase();
                if !crate::_http::is_approved_sharepoint_host(&lower) {
                    return Err(ProtocolError::UntrustedOrigin(
                        "SharePoint token scope outside approved host",
                    ));
                }
                Ok(format!("https://{lower}/.default"))
            }
        }
    }

    fn request_kind(&self) -> RequestKind {
        match self {
            Self::BotFramework => RequestKind::TokenBot,
            Self::Graph => RequestKind::TokenGraph,
            Self::SharePointOrigin(_) => RequestKind::TokenSharePoint,
        }
    }
}

/// Single-tenant client-secret credentials for the bot and Graph app.
/// Redacts the secret in `Debug`.
#[derive(Clone)]
pub struct BotCredentials {
    pub tenant_id: String,
    pub app_id: String,
    client_secret: Zeroizing<String>,
    pub generation: u64,
}

impl BotCredentials {
    pub fn new(
        tenant_id: String,
        app_id: String,
        client_secret: String,
        generation: u64,
    ) -> Result<Self, ProtocolError> {
        validate_id(&tenant_id, "tenant id")?;
        validate_id(&app_id, "app id")?;
        if client_secret.trim().is_empty() {
            return Err(ProtocolError::InvalidConfig("empty client secret"));
        }
        Ok(Self {
            tenant_id,
            app_id,
            client_secret: Zeroizing::new(client_secret),
            generation,
        })
    }
}

impl fmt::Debug for BotCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BotCredentials")
            .field("tenant_id", &self.tenant_id)
            .field("app_id", &self.app_id)
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

/// Dedicated single-tenant certificate-assertion credentials for the selected-site
/// SharePoint reader (ADR 0011). Redacts the private key in `Debug`.
#[derive(Clone)]
pub struct SiteReaderCredentials {
    pub tenant_id: String,
    pub app_id: String,
    pub cert_thumbprint_s256: String,
    private_key_pem: Zeroizing<String>,
    pub generation: u64,
}

impl SiteReaderCredentials {
    pub fn new(
        tenant_id: String,
        app_id: String,
        cert_thumbprint_s256: String,
        private_key_pem: String,
        generation: u64,
    ) -> Result<Self, ProtocolError> {
        validate_id(&tenant_id, "site reader tenant id")?;
        validate_id(&app_id, "site reader app id")?;
        validate_id(&cert_thumbprint_s256, "certificate thumbprint")?;
        if private_key_pem.trim().is_empty() {
            return Err(ProtocolError::InvalidConfig(
                "empty site reader private key",
            ));
        }
        // Validate PEM key parse eagerly so bad keys fail at construction.
        EncodingKey::from_rsa_pem(private_key_pem.as_bytes())
            .map_err(|_| ProtocolError::InvalidConfig("invalid RSA private key PEM"))?;
        Ok(Self {
            tenant_id,
            app_id,
            cert_thumbprint_s256,
            private_key_pem: Zeroizing::new(private_key_pem),
            generation,
        })
    }
}

impl fmt::Debug for SiteReaderCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SiteReaderCredentials")
            .field("tenant_id", &self.tenant_id)
            .field("app_id", &self.app_id)
            .field("cert_thumbprint_s256", &self.cert_thumbprint_s256)
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct TokenCacheKey {
    audience: TokenAudience,
    tenant_id: String,
    app_id: String,
    generation: u64,
}

#[derive(Clone)]
struct CachedAccessToken {
    token: AccessToken,
    expires_at: Timestamp,
}

#[derive(Serialize)]
struct ClientAssertionClaims<'a> {
    aud: &'a str,
    iss: &'a str,
    sub: &'a str,
    jti: String,
    nbf: i64,
    iat: i64,
    exp: i64,
}

/// Outbound OAuth2 token provider partitioned by resource, tenant, app, and
/// credential generation. Coalesces concurrent refreshes for the same key and
/// never holds a lock across network calls.
pub struct TokenProvider {
    transport: Arc<dyn HttpTransport>,
    clock: Clock,
    cache: Mutex<HashMap<TokenCacheKey, CachedAccessToken>>,
    in_flight: std::sync::Mutex<HashMap<TokenCacheKey, Arc<Notify>>>,
}

struct TokenFlightGuard<'a> {
    map: &'a std::sync::Mutex<HashMap<TokenCacheKey, Arc<Notify>>>,
    key: TokenCacheKey,
    notify: Arc<Notify>,
}

impl Drop for TokenFlightGuard<'_> {
    fn drop(&mut self) {
        self.map
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.key);
        self.notify.notify_waiters();
    }
}

impl TokenProvider {
    pub fn new(transport: Arc<dyn HttpTransport>, clock: Clock) -> Self {
        Self {
            transport,
            clock,
            cache: Mutex::new(HashMap::new()),
            in_flight: std::sync::Mutex::new(HashMap::new()),
        }
    }

    fn claim_flight(&self, cache_key: &TokenCacheKey) -> Result<Arc<Notify>, Arc<Notify>> {
        let mut flights = self
            .in_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(existing) = flights.get(cache_key) {
            Err(Arc::clone(existing))
        } else {
            let notify = Arc::new(Notify::new());
            flights.insert(cache_key.clone(), Arc::clone(&notify));
            Ok(notify)
        }
    }

    /// Acquire a valid bearer token for `BotFramework` or `Graph` using
    /// `oauth2` client credentials with body authentication.
    pub async fn bot_token(
        &self,
        creds: &BotCredentials,
        audience: TokenAudience,
    ) -> Result<AccessToken, ProtocolError> {
        if matches!(audience, TokenAudience::SharePointOrigin(_)) {
            return Err(ProtocolError::InvalidInput(
                "bot credentials cannot request SharePoint audience",
            ));
        }
        let cache_key = TokenCacheKey {
            audience: audience.clone(),
            tenant_id: creds.tenant_id.clone(),
            app_id: creds.app_id.clone(),
            generation: creds.generation,
        };
        let notify = loop {
            if let Some(cached) = self.cached_valid(&cache_key).await {
                return Ok(cached);
            }
            match self.claim_flight(&cache_key) {
                Ok(notify) => break notify,
                Err(waiter) => waiter.notified().await,
            }
        };
        let _guard = TokenFlightGuard {
            map: &self.in_flight,
            key: cache_key.clone(),
            notify,
        };

        let scope = audience.scope_string()?;
        let kind = audience.request_kind();
        let token_endpoint = tenant_token_endpoint(&creds.tenant_id)?;
        let response = self
            .execute_oauth_exchange(
                kind,
                token_endpoint,
                creds.app_id.clone(),
                Some(creds.client_secret.as_str().to_owned()),
                scope,
                None,
            )
            .await?;

        self.store_token(cache_key, response).await
    }

    /// Acquire a valid SharePoint resource token using a fresh, short-lived
    /// PS256 JWT certificate assertion (never retained after exchange).
    pub async fn sharepoint_token(
        &self,
        creds: &SiteReaderCredentials,
        sharepoint_host: &str,
    ) -> Result<AccessToken, ProtocolError> {
        let audience = TokenAudience::SharePointOrigin(sharepoint_host.to_ascii_lowercase());
        let scope = audience.scope_string()?;
        let cache_key = TokenCacheKey {
            audience: audience.clone(),
            tenant_id: creds.tenant_id.clone(),
            app_id: creds.app_id.clone(),
            generation: creds.generation,
        };
        let notify = loop {
            if let Some(cached) = self.cached_valid(&cache_key).await {
                return Ok(cached);
            }
            match self.claim_flight(&cache_key) {
                Ok(notify) => break notify,
                Err(waiter) => waiter.notified().await,
            }
        };
        let _guard = TokenFlightGuard {
            map: &self.in_flight,
            key: cache_key.clone(),
            notify,
        };

        let token_endpoint = tenant_token_endpoint(&creds.tenant_id)?;
        let assertion = build_ps256_assertion(creds, &token_endpoint, (self.clock)())?;
        let response = self
            .execute_oauth_exchange(
                RequestKind::TokenSharePoint,
                token_endpoint,
                creds.app_id.clone(),
                None,
                scope,
                Some(assertion),
            )
            .await?;

        self.store_token(cache_key, response).await
    }

    async fn cached_valid(&self, key: &TokenCacheKey) -> Option<AccessToken> {
        let now = (self.clock)();
        let guard = self.cache.lock().await;
        let entry = guard.get(key)?;
        if entry.expires_at.as_second() - TOKEN_EXPIRY_MARGIN_SECS > now.as_second() {
            Some(entry.token.clone())
        } else {
            None
        }
    }

    async fn store_token(
        &self,
        key: TokenCacheKey,
        token_resp: oauth2::basic::BasicTokenResponse,
    ) -> Result<AccessToken, ProtocolError> {
        let now = (self.clock)();
        let expires_in = token_resp
            .expires_in()
            .unwrap_or(Duration::from_secs(3600))
            .as_secs()
            .min(86_400) as i64;
        let expires_at = Timestamp::from_second(now.as_second().saturating_add(expires_in))
            .map_err(|_| ProtocolError::Decode {
                operation: key.audience.request_kind().as_str(),
            })?;
        let access = AccessToken::new(token_resp.access_token().secret().to_owned());
        let mut guard = self.cache.lock().await;
        guard.insert(
            key,
            CachedAccessToken {
                token: access.clone(),
                expires_at,
            },
        );
        Ok(access)
    }

    async fn execute_oauth_exchange(
        &self,
        kind: RequestKind,
        token_endpoint: String,
        app_id: String,
        client_secret: Option<String>,
        scope: String,
        assertion: Option<Zeroizing<String>>,
    ) -> Result<oauth2::basic::BasicTokenResponse, ProtocolError> {
        let token_url = TokenUrl::new(token_endpoint)
            .map_err(|_| ProtocolError::InvalidConfig("invalid token URL"))?;
        let mut client = BasicClient::new(ClientId::new(app_id))
            .set_token_uri(token_url)
            .set_auth_type(AuthType::RequestBody);
        if let Some(secret) = client_secret {
            client = client.set_client_secret(ClientSecret::new(secret));
        }
        let mut request = client
            .exchange_client_credentials()
            .add_scope(Scope::new(scope));
        if let Some(ref jwt) = assertion {
            request = request
                .add_extra_param(
                    "client_assertion_type",
                    "urn:ietf:params:oauth:client-assertion-type:jwt-bearer",
                )
                .add_extra_param("client_assertion", jwt.as_str());
        }

        let oauth_client = OAuthTransportAdapter {
            transport: Arc::clone(&self.transport),
            clock: Arc::clone(&self.clock),
            kind,
        };

        let result = request
            .request_async(&oauth_client)
            .await
            .map_err(|err| match err {
                oauth2::RequestTokenError::Request(proto) => proto,
                oauth2::RequestTokenError::ServerResponse(_) => {
                    ProtocolError::AuthFailed(kind.as_str())
                }
                oauth2::RequestTokenError::Parse(_, _) => ProtocolError::Decode {
                    operation: kind.as_str(),
                },
                oauth2::RequestTokenError::Other(_) => ProtocolError::Transient {
                    operation: kind.as_str(),
                    status: None,
                    retry_after: None,
                },
            });
        drop(assertion);
        result
    }
}

struct OAuthTransportAdapter {
    transport: Arc<dyn HttpTransport>,
    clock: Clock,
    kind: RequestKind,
}

impl<'c> oauth2::AsyncHttpClient<'c> for OAuthTransportAdapter {
    type Error = ProtocolError;
    type Future = std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<OAuthHttpResponse, Self::Error>> + Send + 'c>,
    >;

    fn call(&'c self, req: OAuthHttpRequest) -> Self::Future {
        let transport = Arc::clone(&self.transport);
        let clock = Arc::clone(&self.clock);
        let kind = self.kind;
        Box::pin(async move {
            let url = Url::parse(&req.uri().to_string())
                .map_err(|_| ProtocolError::InvalidConfig("token request URL"))?;
            let method = match *req.method() {
                http::Method::GET => HttpMethod::Get,
                http::Method::POST => HttpMethod::Post,
                _ => {
                    return Err(ProtocolError::InvalidInput("unsupported token HTTP method"));
                }
            };
            let resp = transport
                .send(HttpRequest {
                    kind,
                    method,
                    url,
                    headers: req.headers().clone(),
                    body: Some(req.into_body()),
                    max_response_bytes: MAX_JSON_RESPONSE_BYTES,
                })
                .await
                .map_err(|e| map_transport_error(kind, e))?;
            if resp.status != 200 {
                return Err(map_http_status(kind, resp.status, &resp.headers, clock()));
            }
            let mut builder = http::Response::builder().status(resp.status);
            for (name, value) in &resp.headers {
                builder = builder.header(name, value);
            }
            builder
                .body(resp.body)
                .map_err(|_| ProtocolError::Decode {
                    operation: kind.as_str(),
                })
                .map(|r: OAuthHttpResponse| r)
        })
    }
}

fn tenant_token_endpoint(tenant_id: &str) -> Result<String, ProtocolError> {
    let tid = validate_id(tenant_id, "tenant id")?;
    Ok(format!(
        "https://login.microsoftonline.com/{tid}/oauth2/v2.0/token"
    ))
}

fn build_ps256_assertion(
    creds: &SiteReaderCredentials,
    token_endpoint: &str,
    now: Timestamp,
) -> Result<Zeroizing<String>, ProtocolError> {
    let mut jti_bytes = [0u8; 16];
    SystemRandom::new()
        .fill(&mut jti_bytes)
        .map_err(|_| ProtocolError::AuthFailed("jti randomness failed"))?;
    let jti = hex::encode(jti_bytes);
    let now_sec = now.as_second();
    let mut header = Header::new(Algorithm::PS256);
    header.typ = Some("JWT".to_owned());
    header.x5t_s256 = Some(creds.cert_thumbprint_s256.clone());

    let claims = ClientAssertionClaims {
        aud: token_endpoint,
        iss: &creds.app_id,
        sub: &creds.app_id,
        jti,
        nbf: now_sec,
        iat: now_sec,
        exp: now_sec.saturating_add(CLIENT_ASSERTION_LIFETIME_SECS),
    };
    let encoding = EncodingKey::from_rsa_pem(creds.private_key_pem.as_bytes())
        .map_err(|_| ProtocolError::InvalidConfig("invalid RSA private key PEM"))?;
    let jwt = encode(&header, &claims, &encoding)
        .map_err(|_| ProtocolError::AuthFailed("PS256 assertion signing failed"))?;
    Ok(Zeroizing::new(jwt))
}
