//! Live RFC 9728 Protected Resource Metadata + RFC 8414 / OpenID Connect
//! Authorization Server discovery via `rmcp::transport::auth::AuthorizationManager`.
//!
//! Writes no configuration or state.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use rmcp::transport::auth::{
    AuthError, AuthorizationManager, AuthorizationMetadata, AuthorizationMetadataSource,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use super::_http::{
    AdmittedOAuthHttpClient, CapturedResourceMetadata, client as http_client, redact_url,
    run_async, sanitize_auth_error, string_list,
};
use super::McpError;

/// IETF Identity Assertion JWT Authorization Grant type advertised by EMA servers.
pub const JWT_BEARER_GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:jwt-bearer";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// Public report emitted by `instrukt mcp discover <url> [--json]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryReport {
    pub url: String,
    pub resource: Option<String>,
    pub authorization_servers: Vec<String>,
    /// The issuer a declared client's pin is compared with at sign-in. It can
    /// differ from the `authorization_servers` entry in a root trailing slash.
    pub issuer: Option<String>,
    pub scopes_supported: Vec<String>,
    pub registration_supported: bool,
    pub pkce_s256_supported: bool,
    pub iss_parameter_supported: bool,
    pub openid_provider: bool,
    pub signed_return_offered: bool,
    pub ema_jwt_bearer_supported: bool,
}

/// Provider-side signed-return capabilities extracted from authorization server
/// discovery metadata (`mcp-access`, "The signed return").
///
/// Constructed only by [`signed_return_offer`], which guarantees `key_set` is
/// non-empty and admitted and `algorithms` is non-empty and restricted to the
/// supported asymmetric set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SignedReturnOffer {
    key_set: String,
    algorithms: Vec<String>,
}

impl SignedReturnOffer {
    pub(crate) fn into_parts(self) -> (String, Vec<String>) {
        (self.key_set, self.algorithms)
    }
}

/// Whether `value` names the OIDC hybrid `code id_token` response type as an
/// unordered two-token set separated by ASCII whitespace.
pub(crate) fn is_code_id_token_response_type(value: &str) -> bool {
    let mut tokens = value.split_ascii_whitespace();
    matches!(
        (tokens.next(), tokens.next(), tokens.next()),
        (Some("code"), Some("id_token"), None) | (Some("id_token"), Some("code"), None)
    )
}

/// Shared predicate deciding whether an authorization server's discovery
/// metadata offers a supported OIDC signed authorization response (`code id_token`).
///
/// Does not require `userinfo_endpoint` because `sign_in.identity` may supply
/// the speaker's email address instead.
pub(crate) fn signed_return_offer(metadata: &AuthorizationMetadata) -> Option<SignedReturnOffer> {
    let supports_hybrid = metadata
        .response_types_supported
        .as_ref()
        .is_some_and(|types| types.iter().any(|rt| is_code_id_token_response_type(rt)));
    if !supports_hybrid {
        return None;
    }
    let key_set = metadata
        .jwks_uri
        .as_deref()
        .and_then(non_empty)
        .filter(|uri| instrukt_core::config::mcp_address_admitted(uri))?;
    let advertised = string_list(
        metadata
            .additional_fields
            .get("id_token_signing_alg_values_supported"),
    );
    let algorithms = super::_id_token::filter_supported_asymmetric_algs(&advertised);
    if algorithms.is_empty() {
        return None;
    }
    Some(SignedReturnOffer {
        key_set: key_set.to_owned(),
        algorithms,
    })
}

/// Full discovered authorization server metadata used internally by sign-in
/// and dynamic registration flows.
#[derive(Debug, Clone)]
pub(crate) struct DiscoveredAuth {
    pub initial_scopes: Vec<String>,
    pub report: DiscoveryReport,
    pub metadata: AuthorizationMetadata,
    pub issuer: String,
    pub meter: Option<instrukt_outside::CallMeter>,
    pub service: String,
    pub caller: String,
}

impl DiscoveredAuth {
    /// Where this server's OAuth/OIDC HTTP calls are counted.
    pub(crate) fn counting(&self) -> super::_http::CallCounting<'_> {
        super::_http::CallCounting {
            meter: self.meter.as_ref(),
            service: &self.service,
            caller: &self.caller,
        }
    }

    pub(crate) fn authorization_endpoint(&self) -> Option<&str> {
        non_empty(&self.metadata.authorization_endpoint)
    }

    pub(crate) fn token_endpoint(&self) -> Option<&str> {
        non_empty(&self.metadata.token_endpoint)
    }

    pub(crate) fn registration_endpoint(&self) -> Option<&str> {
        self.metadata
            .registration_endpoint
            .as_deref()
            .and_then(non_empty)
    }

    pub(crate) fn revocation_endpoint(&self) -> Option<&str> {
        additional_str(&self.metadata, "revocation_endpoint")
    }

    pub(crate) fn userinfo_endpoint(&self) -> Option<&str> {
        additional_str(&self.metadata, "userinfo_endpoint")
    }

    pub(crate) fn jwks_uri(&self) -> Option<&str> {
        self.metadata.jwks_uri.as_deref().and_then(non_empty)
    }

    pub(crate) fn token_endpoint_auth_methods(&self) -> Vec<String> {
        string_list(
            self.metadata
                .additional_fields
                .get("token_endpoint_auth_methods_supported"),
        )
    }
}

/// Builds a configured `rmcp` `AuthorizationManager` backed by
/// `AdmittedOAuthHttpClient` and seeded with discovered `metadata`.
pub(crate) fn auth_manager(
    server_url: &str,
    auth: &DiscoveredAuth,
) -> Result<AuthorizationManager, McpError> {
    let parsed = validate_probe_url(server_url)?;
    let http = AdmittedOAuthHttpClient::new(server_url, CONNECT_TIMEOUT, REQUEST_TIMEOUT)?
        .with_meter(auth.meter.clone(), &auth.service, &auth.caller);
    run_async(server_url, async {
        let mut manager = AuthorizationManager::new_with_oauth_http_client(parsed, Arc::new(http))
            .await
            .map_err(|error| McpError::Server {
                server: server_url.to_owned(),
                cause: format!("failed to initialize OAuth manager: {error}"),
            })?;
        manager.set_metadata(auth.metadata.clone());
        Ok::<_, McpError>(manager)
    })?
}

struct LiveResolution {
    initial_scopes: Vec<String>,
    resolution: Result<rmcp::transport::auth::AuthorizationMetadataResolution, AuthError>,
    captured: CapturedResourceMetadata,
}

/// Probe a remote MCP server's HTTPS (or loopback HTTP) URL live and report
/// its RFC 9728 / RFC 8414 / OIDC / EMA capabilities. Writes nothing.
pub fn discover(url: &str) -> Result<DiscoveryReport, McpError> {
    discover_metered(url, None)
}

/// Like [`discover`], recording every HTTP probe into `meter`.
pub fn discover_metered(
    url: &str,
    meter: Option<&instrukt_outside::CallMeter>,
) -> Result<DiscoveryReport, McpError> {
    let LiveResolution {
        resolution,
        captured,
        ..
    } = resolve_live(url, "mcp", "mcp.discover", meter)?;
    classify_discovery_resolution(url, resolution, captured)
}

fn classify_discovery_resolution(
    url: &str,
    resolution: Result<rmcp::transport::auth::AuthorizationMetadataResolution, AuthError>,
    captured: CapturedResourceMetadata,
) -> Result<DiscoveryReport, McpError> {
    let safe_url = redact_url(url);
    match resolution {
        Ok(resolved) if resolved.source.is_discovered() => {
            Ok(build_report(url, &captured, &resolved.metadata))
        }
        Ok(_) => Ok(empty_report(url, None, Vec::new(), Vec::new())),
        Err(AuthError::AuthorizationServersUnavailable {
            authorization_servers,
            ..
        }) => Ok(empty_report(
            url,
            captured.resource,
            authorization_servers,
            captured.scopes_supported,
        )),
        Err(error @ (AuthError::DiscoveryRequestFailed { .. } | AuthError::HttpError(_))) => {
            Err(McpError::Unreachable {
                server: safe_url.clone(),
                url: safe_url,
                cause: sanitize_auth_error(&error),
            })
        }
        Err(error) => Err(McpError::Server {
            server: safe_url,
            cause: format!(
                "OAuth metadata discovery failed: {}",
                sanitize_auth_error(&error)
            ),
        }),
    }
}

/// Discover authorization server metadata for sign-in,
/// enforcing RFC 9728 `resource` and RFC 8414 `issuer` matching.
pub(crate) fn discover_auth(
    url: &str,
    service: &str,
    caller: &str,
    meter: Option<&instrukt_outside::CallMeter>,
) -> Result<DiscoveredAuth, McpError> {
    let LiveResolution {
        resolution,
        captured,
        initial_scopes,
    } = resolve_live(url, service, caller, meter)?;
    let safe_url = redact_url(url);
    let resolved = resolution.map_err(|error| McpError::Server {
        server: safe_url.clone(),
        cause: format!(
            "OAuth metadata discovery failed: {}",
            sanitize_auth_error(&error)
        ),
    })?;
    if resolved.source != AuthorizationMetadataSource::ProtectedResourceMetadata {
        return Err(McpError::Server {
            server: safe_url,
            cause: "server published no readable RFC 9728 protected resource metadata".into(),
        });
    }
    if let Some(ref declared) = captured.resource
        && declared.trim_end_matches('/') != url.trim_end_matches('/')
    {
        return Err(McpError::Server {
            server: url.to_owned(),
            cause: format!(
                "protected resource metadata `resource` (`{declared}`) does not match server URL `{url}`"
            ),
        });
    }
    let metadata = resolved.metadata;
    let issuer = pinned_issuer(&captured, &metadata).ok_or_else(|| McpError::Server {
        server: url.to_owned(),
        cause: "authorization server discovery metadata omits `issuer`".into(),
    })?;
    let report = build_report(url, &captured, &metadata);
    Ok(DiscoveredAuth {
        initial_scopes,
        report,
        metadata,
        issuer,
        meter: meter.cloned(),
        service: service.to_owned(),
        caller: caller.to_owned(),
    })
}

/// Probes the MCP endpoint with an unauthenticated `POST initialize` so servers
/// advertising RFC 9728 `WWW-Authenticate` challenges only on POST requests are
/// discovered, while unreachable/5xx/429 responses surface as
/// `McpError::Unreachable` rather than looking like a non-OAuth server.
async fn probe_post_initialize_challenge(
    url: &str,
    service: &str,
    caller: &str,
    meter: Option<&instrukt_outside::CallMeter>,
) -> Result<Option<String>, McpError> {
    let client = http_client(url, CONNECT_TIMEOUT, REQUEST_TIMEOUT, false)?;
    let init_body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": super::_client::INITIALIZE,
        "params": {
            "protocolVersion": super::_client::PROTOCOL_VERSIONS[0],
            "capabilities": {},
            "clientInfo": {
                "name": "instrukt",
                "version": instrukt_core::BUILD_VERSION,
            }
        }
    });
    let safe_url = redact_url(url);
    let request = client
        .post(url)
        .header(http::header::ACCEPT, "application/json, text/event-stream")
        .json(&init_body);
    let response = match meter {
        Some(meter) => {
            let key = instrukt_outside::CallKey::new(
                service,
                instrukt_outside::http::origin_scope(url),
                caller,
            );
            instrukt_outside::http::send_metered(
                request,
                meter,
                &key,
                instrukt_outside::ChargeRule::AllCharged,
            )
            .await
        }
        None => request.send().await,
    }
    .map_err(|error| McpError::Unreachable {
        server: safe_url.clone(),
        url: safe_url.clone(),
        cause: error.without_url().to_string(),
    })?;
    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        let mut fallback = None;
        for value in response.headers().get_all(http::header::WWW_AUTHENTICATE) {
            let Ok(text) = value.to_str() else {
                continue;
            };
            if text.contains("resource_metadata") {
                return Ok(Some(text.to_owned()));
            }
            if fallback.is_none() {
                fallback = Some(text.to_owned());
            }
        }
        return Ok(fallback);
    }
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
        return Err(McpError::Unreachable {
            server: safe_url.clone(),
            url: safe_url,
            cause: format!("HTTP {}", status.as_u16()),
        });
    }
    Ok(None)
}

fn resolve_live(
    url: &str,
    service: &str,
    caller: &str,
    meter: Option<&instrukt_outside::CallMeter>,
) -> Result<LiveResolution, McpError> {
    let parsed = validate_probe_url(url)?;
    let prm_slot = Arc::new(Mutex::new(None));
    let http = AdmittedOAuthHttpClient::new(url, CONNECT_TIMEOUT, REQUEST_TIMEOUT)?
        .with_meter(meter.cloned(), service, caller)
        .with_prm_observer(Arc::clone(&prm_slot));
    let (resolution, initial_scopes) = run_async(url, async {
        let challenge = probe_post_initialize_challenge(url, service, caller, meter).await?;
        let manager = AuthorizationManager::new_with_oauth_http_client(parsed, Arc::new(http))
            .await
            .map_err(|error| McpError::Server {
                server: url.to_owned(),
                cause: format!(
                    "failed to initialize OAuth discovery: {}",
                    sanitize_auth_error(&error)
                ),
            })?;
        let resolution = manager
            .resolve_metadata_from_challenge(challenge.as_deref())
            .await;
        Ok::<_, McpError>((resolution, manager.select_initial_scopes(&[]).await))
    })??;
    let captured = prm_slot
        .lock()
        .ok()
        .and_then(|guard| guard.clone())
        .unwrap_or_default();
    Ok(LiveResolution {
        initial_scopes,
        resolution,
        captured,
    })
}

/// The issuer sign-in holds a declared client's pin to: the one the
/// authorization server's own metadata names, otherwise the first one the
/// protected resource lists.
fn pinned_issuer(
    captured: &CapturedResourceMetadata,
    metadata: &AuthorizationMetadata,
) -> Option<String> {
    metadata
        .issuer
        .clone()
        .or_else(|| captured.authorization_servers.first().cloned())
}

fn build_report(
    url: &str,
    captured: &CapturedResourceMetadata,
    metadata: &AuthorizationMetadata,
) -> DiscoveryReport {
    let authorization_servers = if !captured.authorization_servers.is_empty() {
        captured.authorization_servers.clone()
    } else {
        metadata.issuer.clone().into_iter().collect()
    };
    let scopes_supported = if !captured.scopes_supported.is_empty() {
        captured.scopes_supported.clone()
    } else {
        metadata.scopes_supported.clone().unwrap_or_default()
    };
    let registration_supported = metadata
        .registration_endpoint
        .as_deref()
        .and_then(non_empty)
        .is_some();
    let pkce_s256_supported = metadata
        .code_challenge_methods_supported
        .as_ref()
        .is_some_and(|methods| methods.iter().any(|m| m == "S256"));
    let iss_parameter_supported = metadata
        .additional_fields
        .get("authorization_response_iss_parameter_supported")
        .and_then(Value::as_bool)
        == Some(true);
    let openid_provider = additional_str(metadata, "userinfo_endpoint").is_some()
        && metadata.jwks_uri.as_deref().and_then(non_empty).is_some();
    let signed_return_offered = signed_return_offer(metadata).is_some();
    let ema_jwt_bearer_supported =
        string_list(metadata.additional_fields.get("grant_types_supported"))
            .iter()
            .any(|g| g == JWT_BEARER_GRANT_TYPE);

    DiscoveryReport {
        url: url.to_owned(),
        resource: captured.resource.clone(),
        authorization_servers,
        issuer: pinned_issuer(captured, metadata),
        scopes_supported,
        registration_supported,
        pkce_s256_supported,
        iss_parameter_supported,
        openid_provider,
        signed_return_offered,
        ema_jwt_bearer_supported,
    }
}

fn empty_report(
    url: &str,
    resource: Option<String>,
    authorization_servers: Vec<String>,
    scopes_supported: Vec<String>,
) -> DiscoveryReport {
    DiscoveryReport {
        url: url.to_owned(),
        resource,
        authorization_servers,
        issuer: None,
        scopes_supported,
        registration_supported: false,
        pkce_s256_supported: false,
        iss_parameter_supported: false,
        openid_provider: false,
        signed_return_offered: false,
        ema_jwt_bearer_supported: false,
    }
}

fn non_empty(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn additional_str<'a>(metadata: &'a AuthorizationMetadata, key: &str) -> Option<&'a str> {
    metadata
        .additional_fields
        .get(key)
        .and_then(Value::as_str)
        .and_then(non_empty)
}

fn validate_probe_url(url: &str) -> Result<Url, McpError> {
    if !instrukt_core::config::mcp_address_admitted(url) {
        return Err(McpError::Server {
            server: url.to_owned(),
            cause: "address must be https (or loopback http)".into(),
        });
    }
    Url::parse(url).map_err(|error| McpError::Server {
        server: url.to_owned(),
        cause: format!("invalid URL: {error}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_request_failure_returns_unreachable_instead_of_empty_report() {
        let endpoint = "https://user:secret@mcp.example.com/v1?api_key=leak";
        let metadata_url =
            Url::parse("https://auth.example.com/.well-known/oauth-authorization-server").unwrap();
        let error = AuthError::DiscoveryRequestFailed {
            url: metadata_url,
            source: Box::new(std::io::Error::other("HTTP 503")),
        };

        let result = classify_discovery_resolution(
            endpoint,
            Err(error),
            CapturedResourceMetadata::default(),
        );
        assert!(
            matches!(
                result,
                Err(McpError::Unreachable { ref url, .. })
                    if url == "https://mcp.example.com/v1"
            ),
            "expected redacted McpError::Unreachable, got {result:?}"
        );
    }

    #[test]
    fn advertised_servers_without_metadata_still_return_empty_capability_report() {
        let endpoint = "https://mcp.example.com/v1";
        let prm_url =
            Url::parse("https://mcp.example.com/.well-known/oauth-protected-resource").unwrap();
        let error = AuthError::AuthorizationServersUnavailable {
            resource_metadata_url: prm_url,
            authorization_servers: vec!["https://auth.example.com".into()],
        };
        let captured = CapturedResourceMetadata {
            resource: Some(endpoint.into()),
            authorization_servers: vec!["https://auth.example.com".into()],
            scopes_supported: vec!["read".into()],
        };

        let report = classify_discovery_resolution(endpoint, Err(error), captured).unwrap();
        assert_eq!(report.resource.as_deref(), Some(endpoint));
        assert_eq!(
            report.authorization_servers,
            vec!["https://auth.example.com"]
        );
        assert_eq!(report.scopes_supported, vec!["read"]);
        assert!(!report.pkce_s256_supported);
        assert!(!report.registration_supported);
    }

    #[test]
    fn report_names_the_metadata_issuer_when_the_resource_lists_it_with_a_root_slash() {
        let endpoint = "https://mcp.example.com/v1";
        let captured = CapturedResourceMetadata {
            resource: Some(endpoint.into()),
            authorization_servers: vec!["https://auth.example.com/".into()],
            scopes_supported: Vec::new(),
        };
        let mut metadata = AuthorizationMetadata::default();
        metadata.issuer = Some("https://auth.example.com".into());

        let report = build_report(endpoint, &captured, &metadata);

        assert_eq!(report.issuer, metadata.issuer);
        assert_eq!(report.authorization_servers, captured.authorization_servers);
    }

    #[test]
    fn metadata_validation_error_fails_instead_of_returning_empty_report() {
        let endpoint = "https://mcp.example.com/v1";
        let error = AuthError::AuthorizationServerMissingIssuer {
            expected_issuer: "https://auth.example.com".into(),
        };

        let result = classify_discovery_resolution(
            endpoint,
            Err(error),
            CapturedResourceMetadata::default(),
        );
        assert!(
            matches!(result, Err(McpError::Server { .. })),
            "expected McpError::Server, got {result:?}"
        );
    }

    fn hybrid_metadata(
        response_types: Option<&[&str]>,
        jwks_uri: Option<&str>,
        algs: &[&str],
    ) -> AuthorizationMetadata {
        let mut metadata = AuthorizationMetadata::default();
        metadata.issuer = Some("https://auth.example.com".into());
        metadata.response_types_supported =
            response_types.map(|list| list.iter().map(|s| (*s).to_owned()).collect());
        metadata.jwks_uri = jwks_uri.map(str::to_owned);
        metadata.additional_fields.insert(
            "id_token_signing_alg_values_supported".into(),
            serde_json::json!(algs),
        );
        metadata
    }

    #[test]
    fn code_id_token_response_type_accepts_reordered_whitespace_tokens() {
        assert!(is_code_id_token_response_type("  id_token\tcode  "));
    }

    #[test]
    fn code_id_token_response_type_rejects_triple_hybrid() {
        assert!(!is_code_id_token_response_type("code id_token token"));
    }

    #[test]
    fn code_id_token_response_type_rejects_code_only() {
        assert!(!is_code_id_token_response_type("code"));
    }

    #[test]
    fn code_id_token_response_type_rejects_duplicate_code_token() {
        assert!(!is_code_id_token_response_type("code code"));
    }

    #[test]
    fn signed_return_offer_accepts_reordered_tokens_and_omitted_userinfo_and_filters_algs() {
        let metadata = hybrid_metadata(
            Some(&["code", "id_token code"]),
            Some("https://auth.example.com/jwks.json"),
            &["HS256", "EdDSA", "PS256", "RS256", "RS256"],
        );
        let offer = signed_return_offer(&metadata).expect("expected signed-return offer");
        assert_eq!(offer.key_set, "https://auth.example.com/jwks.json");
        assert_eq!(offer.algorithms, ["RS256", "PS256"]);

        let report = build_report(
            "https://mcp.example.com/v1",
            &CapturedResourceMetadata::default(),
            &metadata,
        );
        assert!(report.signed_return_offered);
        assert!(!report.openid_provider);
    }

    #[test]
    fn signed_return_offer_rejects_missing_jwks_uri() {
        let missing = hybrid_metadata(Some(&["code id_token"]), None, &["RS256"]);
        assert!(signed_return_offer(&missing).is_none());
    }

    #[test]
    fn signed_return_offer_rejects_non_https_jwks_uri() {
        let non_https = hybrid_metadata(
            Some(&["code id_token"]),
            Some("http://auth.example.com/jwks.json"),
            &["RS256"],
        );
        assert!(signed_return_offer(&non_https).is_none());
    }

    #[test]
    fn signed_return_offer_rejects_hs256_only_provider() {
        let hs_only = hybrid_metadata(
            Some(&["code id_token"]),
            Some("https://auth.example.com/jwks.json"),
            &["HS256", "HS384"],
        );
        assert!(signed_return_offer(&hs_only).is_none());
    }

    #[test]
    fn signed_return_offer_rejects_eddsa_only_provider() {
        let eddsa_only = hybrid_metadata(
            Some(&["code id_token"]),
            Some("https://auth.example.com/jwks.json"),
            &["EdDSA"],
        );
        assert!(signed_return_offer(&eddsa_only).is_none());
    }

    #[test]
    fn signed_return_offer_rejects_es512_only_provider() {
        let es512_only = hybrid_metadata(
            Some(&["code id_token"]),
            Some("https://auth.example.com/jwks.json"),
            &["ES512"],
        );
        assert!(signed_return_offer(&es512_only).is_none());
    }

    #[test]
    fn signed_return_offer_rejects_triple_hybrid_without_code_id_token() {
        let triple = hybrid_metadata(
            Some(&["code", "code id_token token"]),
            Some("https://auth.example.com/jwks.json"),
            &["RS256"],
        );
        assert!(signed_return_offer(&triple).is_none());
    }
}
