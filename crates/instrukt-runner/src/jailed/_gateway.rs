//! Guest-side Provider HTTP Gateway for jailed Pi invocations.
//!
//! Raw provider API keys live strictly on the company guest and never enter
//! Docker. This gateway reconstructs outbound HTTPS requests against the
//! active candidate's admitted upstream origin, disables HTTP redirects,
//! injects the real provider authentication header from `SecretValue`, forces
//! `provider.data_collection = "deny"` on every OpenRouter request body, and
//! classifies HTTP failure statuses mechanically for ordered failover.

use std::collections::BTreeMap;
use std::time::Duration;

use instrukt_core::config::{JailedProviderCandidate, SecretValue};
use instrukt_outside::{CallKey, CallMeter, ChargeRule};
use reqwest::Client;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use serde_json::{Map, Value};

/// Timeout for one upstream provider HTTP round-trip.
const GATEWAY_TIMEOUT: Duration = Duration::from_secs(120);

/// Mechanical classification of a provider gateway failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GatewayFailureKind {
    /// Missing key or HTTP 401/403 authentication failure.
    AuthFailure,
    /// HTTP 402/429 credit exhaustion or rate limit.
    QuotaOrRateLimit,
    /// HTTP 5xx, transport/TLS failure, timeout, or malformed upstream response.
    ProviderError,
}

/// Outbound request forwarded from Pi's process-local loopback bridge over stdio.
#[derive(Debug, Clone)]
pub struct GatewayRequest {
    pub method: String,
    pub path: String,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

/// Upstream response returned back through the stdio frame channel.
#[derive(Debug, Clone)]
pub struct GatewayResponse {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
    pub failure_kind: Option<GatewayFailureKind>,
}

/// Error constructing or sending a gateway request (never includes secret material).
#[derive(Debug, thiserror::Error)]
pub enum GatewayError {
    #[error("unsupported jailed provider `{0}`")]
    UnsupportedProvider(String),
    #[error("invalid gateway request path `{0}`")]
    InvalidPath(String),
    #[error("invalid HTTP method `{0}`")]
    InvalidMethod(String),
    #[error(
        "OpenRouter requests require a valid JSON object body so no-training routing (`provider.data_collection = \"deny\"`) can be enforced"
    )]
    OpenRouterBodyNotJsonObject,
    #[error("upstream provider request failed: {0}")]
    Transport(String),
}

/// Canonical upstream origin for each admitted Pi API-key provider family.
pub fn canonical_origin(provider: &str) -> Result<&'static str, GatewayError> {
    match provider {
        "google" => Ok("https://generativelanguage.googleapis.com"),
        "anthropic" => Ok("https://api.anthropic.com"),
        "openai" => Ok("https://api.openai.com"),
        "openrouter" => Ok("https://openrouter.ai"),
        "groq" => Ok("https://api.groq.com"),
        "deepseek" => Ok("https://api.deepseek.com"),
        "xai" => Ok("https://api.x.ai"),
        "mistral" => Ok("https://api.mistral.ai"),
        other => Err(GatewayError::UnsupportedProvider(other.to_owned())),
    }
}

/// Validates a relative path from the untrusted container and joins it strictly
/// onto the candidate's admitted origin without permitting host changes or traversal.
pub fn resolve_upstream_url(
    candidate: &JailedProviderCandidate,
    relative_path: &str,
) -> Result<url::Url, GatewayError> {
    if !relative_path.starts_with('/')
        || relative_path.starts_with("//")
        || relative_path.contains("..")
        || relative_path.contains('\\')
        || relative_path.contains('@')
        || relative_path.chars().any(char::is_control)
    {
        return Err(GatewayError::InvalidPath(relative_path.to_owned()));
    }
    let origin_str = match candidate.base_url.as_deref() {
        Some(custom) => custom.trim_end_matches('/'),
        None => canonical_origin(&candidate.provider)?,
    };
    let origin = url::Url::parse(origin_str)
        .map_err(|_| GatewayError::InvalidPath(origin_str.to_owned()))?;
    let base_origin = origin.origin();
    let origin_path = origin.path().trim_end_matches('/');
    let effective_relative = if !origin_path.is_empty()
        && let Some(rest) = relative_path.strip_prefix(origin_path)
        && (rest.is_empty() || rest.starts_with('/') || rest.starts_with('?'))
    {
        rest
    } else {
        relative_path
    };
    let mut joined = url::Url::parse(&format!("{origin_str}{effective_relative}"))
        .map_err(|_| GatewayError::InvalidPath(relative_path.to_owned()))?;
    if joined.origin() != base_origin {
        return Err(GatewayError::InvalidPath(relative_path.to_owned()));
    }
    if candidate.provider == "google" && joined.query().is_some() {
        let kept: Vec<(String, String)> = joined
            .query_pairs()
            .filter(|(k, _)| !k.eq_ignore_ascii_case("key"))
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        if kept.is_empty() {
            joined.set_query(None);
        } else {
            let mut serializer = form_urlencoded::Serializer::new(String::new());
            for (k, v) in kept {
                serializer.append_pair(&k, &v);
            }
            joined.set_query(Some(&serializer.finish()));
        }
    }
    Ok(joined)
}

/// Unconditionally enforces `provider.data_collection = "deny"` on every
/// OpenRouter JSON request body, preserving other compatible `provider` fields.
pub fn enforce_openrouter_no_training(body: &[u8]) -> Result<Vec<u8>, GatewayError> {
    let mut parsed: Value =
        serde_json::from_slice(body).map_err(|_| GatewayError::OpenRouterBodyNotJsonObject)?;
    let Some(root) = parsed.as_object_mut() else {
        return Err(GatewayError::OpenRouterBodyNotJsonObject);
    };
    match root.get_mut("provider") {
        Some(Value::Object(provider_obj)) => {
            provider_obj.insert("data_collection".to_owned(), Value::String("deny".into()));
        }
        _ => {
            let mut provider_obj = Map::new();
            provider_obj.insert("data_collection".to_owned(), Value::String("deny".into()));
            root.insert("provider".to_owned(), Value::Object(provider_obj));
        }
    }
    serde_json::to_vec(&parsed).map_err(|_| GatewayError::OpenRouterBodyNotJsonObject)
}

/// Classifies an upstream HTTP status code into a failover failure category.
pub fn classify_http_status(status: u16) -> Option<GatewayFailureKind> {
    match status {
        200..=299 => None,
        401 | 403 => Some(GatewayFailureKind::AuthFailure),
        402 | 429 => Some(GatewayFailureKind::QuotaOrRateLimit),
        _ => Some(GatewayFailureKind::ProviderError),
    }
}

/// Executes one proxied provider HTTP request on the guest side, streaming
/// response headers and body chunks incrementally via callbacks so Pi and live
/// activity subscribers receive assistant output while generation is in flight.
pub fn forward_request_streaming<H, C>(
    candidate: &JailedProviderCandidate,
    api_key: &SecretValue,
    req: &GatewayRequest,
    meter: Option<&CallMeter>,
    mut on_head: H,
    mut on_chunk: C,
) -> Result<Option<GatewayFailureKind>, GatewayError>
where
    H: FnMut(u16, &BTreeMap<String, String>) -> Result<(), String> + Send,
    C: FnMut(&[u8]) -> Result<(), String> + Send,
{
    let url = resolve_upstream_url(candidate, &req.path)?;
    let method = reqwest::Method::from_bytes(req.method.as_bytes())
        .map_err(|_| GatewayError::InvalidMethod(req.method.clone()))?;
    if !matches!(method, reqwest::Method::POST | reqwest::Method::GET) {
        return Err(GatewayError::InvalidMethod(req.method.clone()));
    }

    let body = if candidate.provider == "openrouter" && method == reqwest::Method::POST {
        enforce_openrouter_no_training(&req.body)?
    } else {
        req.body.clone()
    };

    let mut headers = HeaderMap::new();
    for (k, v) in &req.headers {
        let lower = k.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "host"
                | "connection"
                | "content-length"
                | "transfer-encoding"
                | "authorization"
                | "x-api-key"
                | "x-goog-api-key"
                | "accept-encoding"
        ) {
            continue;
        }
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            headers.insert(name, val);
        }
    }
    if !headers.contains_key(CONTENT_TYPE) && !body.is_empty() {
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    }

    let trimmed_key = api_key.expose().trim();
    if trimmed_key.is_empty() {
        return Err(GatewayError::Transport("provider API key is blank".into()));
    }
    match candidate.provider.as_str() {
        "google" => {
            let val = HeaderValue::from_str(trimmed_key).map_err(|_| {
                GatewayError::Transport("invalid provider API key header bytes".into())
            })?;
            headers.insert(HeaderName::from_static("x-goog-api-key"), val);
        }
        "anthropic" => {
            let val = HeaderValue::from_str(trimmed_key).map_err(|_| {
                GatewayError::Transport("invalid provider API key header bytes".into())
            })?;
            headers.insert(HeaderName::from_static("x-api-key"), val);
        }
        _ => {
            let bearer = format!("Bearer {trimmed_key}");
            let val = HeaderValue::from_str(&bearer).map_err(|_| {
                GatewayError::Transport("invalid provider API key header bytes".into())
            })?;
            headers.insert(AUTHORIZATION, val);
        }
    }

    let call_key = CallKey::new(
        &candidate.provider,
        instrukt_outside::http::origin_scope(url.as_str()),
        "jailed.gateway",
    );

    instrukt_outside::http::ensure_crypto_provider();
    let client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(GATEWAY_TIMEOUT)
        .build()
        .map_err(|e| GatewayError::Transport(e.to_string()))?;

    let status = instrukt_outside::runtime::block_on(async {
        let mut response = match client
            .request(method, url)
            .headers(headers)
            .body(body)
            .send()
            .await
        {
            Ok(resp) => resp,
            Err(e) => {
                if let Some(m) = meter {
                    m.record_transport_failure(&call_key, m.now());
                }
                return Err(GatewayError::Transport(sanitize_transport_error(&e)));
            }
        };

        let status = response.status().as_u16();
        if let Some(m) = meter {
            m.record_http_response(
                &call_key,
                ChargeRule::AllCharged,
                status,
                response.headers(),
                m.now(),
            );
        }

        let mut resp_headers = BTreeMap::new();
        for (name, val) in response.headers() {
            if let Ok(text) = val.to_str() {
                resp_headers.insert(name.as_str().to_owned(), text.to_owned());
            }
        }
        on_head(status, &resp_headers).map_err(GatewayError::Transport)?;

        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| GatewayError::Transport(sanitize_transport_error(&e)))?
        {
            if !chunk.is_empty() {
                on_chunk(&chunk).map_err(GatewayError::Transport)?;
            }
        }
        Ok::<_, GatewayError>(status)
    })
    .map_err(|e| GatewayError::Transport(e.to_string()))??;

    Ok(classify_http_status(status))
}

/// Executes one proxied provider HTTP request on the guest side, collecting the
/// response body (used by callers and tests that inspect the complete payload).
pub fn forward_request(
    candidate: &JailedProviderCandidate,
    api_key: &SecretValue,
    req: &GatewayRequest,
) -> Result<GatewayResponse, GatewayError> {
    forward_request_metered(candidate, api_key, req, None)
}

/// Metered collecting variant of [`forward_request`].
pub fn forward_request_metered(
    candidate: &JailedProviderCandidate,
    api_key: &SecretValue,
    req: &GatewayRequest,
    meter: Option<&CallMeter>,
) -> Result<GatewayResponse, GatewayError> {
    let mut captured_status = 0u16;
    let mut captured_headers = BTreeMap::new();
    let mut captured_body = Vec::new();
    let failure_kind = forward_request_streaming(
        candidate,
        api_key,
        req,
        meter,
        |status, headers| {
            captured_status = status;
            captured_headers = headers.clone();
            Ok(())
        },
        |chunk| {
            captured_body.extend_from_slice(chunk);
            Ok(())
        },
    )?;
    Ok(GatewayResponse {
        status: captured_status,
        headers: captured_headers,
        body: captured_body,
        failure_kind,
    })
}

fn sanitize_transport_error(err: &reqwest::Error) -> String {
    if err.is_timeout() {
        "upstream provider request timed out".to_owned()
    } else if err.is_connect() {
        "could not connect to upstream provider".to_owned()
    } else {
        "upstream provider transport error".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(provider: &str, base_url: Option<&str>) -> JailedProviderCandidate {
        JailedProviderCandidate {
            provider: provider.to_owned(),
            model: "test-model".to_owned(),
            api_key: "${KEY}".to_owned(),
            base_url: base_url.map(str::to_owned),
        }
    }

    #[test]
    fn openrouter_always_forces_data_collection_deny_and_preserves_other_routing_fields() {
        let input = serde_json::json!({
            "model": "google/gemini-2.5-flash",
            "messages": [{"role": "user", "content": "hi"}],
            "provider": {"data_collection": "allow", "order": ["google-vertex"]}
        });
        let out = enforce_openrouter_no_training(&serde_json::to_vec(&input).unwrap()).unwrap();
        let parsed: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(parsed["provider"]["data_collection"], "deny");
        assert_eq!(
            parsed["provider"]["order"],
            serde_json::json!(["google-vertex"])
        );

        let bare = serde_json::json!({"model": "m", "messages": []});
        let out2 = enforce_openrouter_no_training(&serde_json::to_vec(&bare).unwrap()).unwrap();
        let parsed2: Value = serde_json::from_slice(&out2).unwrap();
        assert_eq!(parsed2["provider"]["data_collection"], "deny");

        assert!(matches!(
            enforce_openrouter_no_training(b"not-json"),
            Err(GatewayError::OpenRouterBodyNotJsonObject)
        ));
    }

    #[test]
    fn resolve_upstream_url_blocks_traversal_and_host_overrides() {
        let c = candidate("openrouter", None);
        assert_eq!(
            resolve_upstream_url(&c, "/api/v1/chat/completions")
                .unwrap()
                .as_str(),
            "https://openrouter.ai/api/v1/chat/completions"
        );
        for bad in [
            "http://evil.example/v1",
            "//evil.example/v1",
            "/api/../admin",
            "/@evil.example/v1",
            "relative/path",
        ] {
            assert!(
                resolve_upstream_url(&c, bad).is_err(),
                "expected invalid path for {bad}"
            );
        }
    }
}
