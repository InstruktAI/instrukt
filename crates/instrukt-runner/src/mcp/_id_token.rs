//! Shared OpenID Connect ID-token verification and the single-owner asymmetric
//! signing-algorithm vocabulary for MCP speaker sign-in (`mcp-access`).
//!
//! Serves both the token-endpoint ID token and (in the signed-return profile)
//! the front-channel authorization-response ID token on `jsonwebtoken` 12.0.0
//! (`aws_lc_rs`). Every failure maps to a closed static cause string containing
//! no token, claim, key, or URL text.

use std::time::Duration;

use base64::Engine as _;
use jsonwebtoken::errors::ErrorKind;
use jsonwebtoken::jwk::{
    AlgorithmParameters, EllipticCurve, Jwk, JwkSet, KeyAlgorithm, PublicKeyUse,
};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use serde::Deserialize;
use serde_json::Value;
use subtle::ConstantTimeEq as _;

use super::_http;

/// Small clock-skew allowance for ID-token `exp`, `nbf`, and `iat` checks
/// (OpenID Connect Core 1.0 §3.1.3.7; matches `jsonwebtoken` 12.0.0 default).
pub(crate) const ID_TOKEN_CLOCK_SKEW_SECS: u64 = 60;

/// Single-owner closed set of supported asymmetric ID-token signing algorithms.
///
/// Explicitly excludes symmetric `HS*` algorithms as well as `EdDSA` (whose
/// `c_hash` digest depends on curve) and `ES512` (absent from `jsonwebtoken`
/// 12.0.0). Every discovery, pinning, and verification path consumes this set.
const SUPPORTED_ASYMMETRIC_ALGS: &[(&str, Algorithm)] = &[
    ("RS256", Algorithm::RS256),
    ("RS384", Algorithm::RS384),
    ("RS512", Algorithm::RS512),
    ("PS256", Algorithm::PS256),
    ("PS384", Algorithm::PS384),
    ("PS512", Algorithm::PS512),
    ("ES256", Algorithm::ES256),
    ("ES384", Algorithm::ES384),
];

pub(crate) const CAUSE_INVALID_HEADER: &str = "id_token has an invalid JWT header";
pub(crate) const CAUSE_UNSUPPORTED_ALG: &str =
    "id_token uses an unsupported or unpinned signing algorithm";
pub(crate) const CAUSE_JWKS_UNADMITTED: &str = "key set address is not admitted";
pub(crate) const CAUSE_JWKS_INVALID: &str = "key set response is not valid JWKS JSON";
pub(crate) const CAUSE_NO_SIGNING_KEY: &str = "matching signing key not found in key set";
pub(crate) const CAUSE_INVALID_JWK: &str = "unsupported signing key in key set";
pub(crate) const CAUSE_INVALID_SIGNATURE: &str = "id_token signature verification failed";
pub(crate) const CAUSE_EXPIRED: &str = "id_token has expired";
pub(crate) const CAUSE_NOT_YET_VALID: &str = "id_token is not yet valid";
pub(crate) const CAUSE_ISSUER_MISMATCH: &str = "id_token issuer does not match expected issuer";
pub(crate) const CAUSE_AUDIENCE_MISMATCH: &str = "id_token audience does not match client";
pub(crate) const CAUSE_MISSING_SUB: &str = "id_token missing subject";
pub(crate) const CAUSE_NONCE_MISMATCH: &str = "id_token nonce does not match sign-in";
pub(crate) const CAUSE_INVALID_CLAIMS: &str = "id_token claims failed verification";
pub(crate) const CAUSE_MISSING_ID_TOKEN: &str = "signed return omitted id_token";
pub(crate) const CAUSE_AZP_MISMATCH: &str = "id_token authorized party does not match client";
pub(crate) const CAUSE_ISSUED_BEFORE_SIGN_IN: &str =
    "id_token was issued before this sign-in began";
pub(crate) const CAUSE_MISSING_C_HASH: &str = "id_token omitted c_hash";
pub(crate) const CAUSE_C_HASH_MISMATCH: &str = "id_token c_hash does not match authorization code";

/// Verified issuer and subject extracted from an ID token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VerifiedIdToken {
    pub iss: String,
    pub sub: String,
}

/// Pinned expectations checked against the front-channel ID token in a signed
/// authorization response (`code id_token`) before any token exchange.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SignedReturnExpectation<'a> {
    pub issuer: &'a str,
    pub client_id: &'a str,
    pub allowed_algorithms: &'a [String],
    pub expected_nonce: &'a str,
    pub code: &'a str,
    pub sign_in_started_at: i64,
}

/// Parse one JWS algorithm name into the closed supported asymmetric set.
pub(crate) fn parse_supported_asymmetric_alg(name: &str) -> Option<Algorithm> {
    SUPPORTED_ASYMMETRIC_ALGS
        .iter()
        .find_map(|&(canonical, alg)| (canonical == name).then_some(alg))
}

/// Filter advertised algorithm names to deduplicated canonical entries in the
/// closed supported asymmetric set, preserving canonical supported order.
pub(crate) fn filter_supported_asymmetric_algs(names: &[String]) -> Vec<String> {
    SUPPORTED_ASYMMETRIC_ALGS
        .iter()
        .filter(|&&(canonical, _)| names.iter().any(|n| n == canonical))
        .map(|&(canonical, _)| canonical.to_owned())
        .collect()
}

/// Whether `alg` belongs to the closed supported asymmetric set.
pub(crate) fn is_supported_asymmetric_alg(alg: Algorithm) -> bool {
    SUPPORTED_ASYMMETRIC_ALGS
        .iter()
        .any(|&(_, supported)| supported == alg)
}

fn key_algorithm_matches(jwk_alg: KeyAlgorithm, alg: Algorithm) -> bool {
    matches!(
        (jwk_alg, alg),
        (KeyAlgorithm::RS256, Algorithm::RS256)
            | (KeyAlgorithm::RS384, Algorithm::RS384)
            | (KeyAlgorithm::RS512, Algorithm::RS512)
            | (KeyAlgorithm::PS256, Algorithm::PS256)
            | (KeyAlgorithm::PS384, Algorithm::PS384)
            | (KeyAlgorithm::PS512, Algorithm::PS512)
            | (KeyAlgorithm::ES256, Algorithm::ES256)
            | (KeyAlgorithm::ES384, Algorithm::ES384)
    )
}

fn key_family_matches(params: &AlgorithmParameters, alg: Algorithm) -> bool {
    match alg {
        Algorithm::RS256
        | Algorithm::RS384
        | Algorithm::RS512
        | Algorithm::PS256
        | Algorithm::PS384
        | Algorithm::PS512 => matches!(params, AlgorithmParameters::RSA(_)),
        Algorithm::ES256 => matches!(
            params,
            AlgorithmParameters::EllipticCurve(ec) if ec.curve == EllipticCurve::P256
        ),
        Algorithm::ES384 => matches!(
            params,
            AlgorithmParameters::EllipticCurve(ec) if ec.curve == EllipticCurve::P384
        ),
        _ => false,
    }
}

/// Select the signing candidate JWK from `jwks` for `alg` and optional `kid`.
///
/// Never selects keys marked `use: "enc"` (or any `use` other than `"sig"`),
/// keys whose `alg` disagrees with `alg`, or keys whose key type / elliptic
/// curve does not match `alg`.
pub(crate) fn select_signing_jwk<'a>(
    jwks: &'a JwkSet,
    alg: Algorithm,
    kid: Option<&str>,
) -> Option<&'a Jwk> {
    if !is_supported_asymmetric_alg(alg) {
        return None;
    }
    let mut candidates = jwks.keys.iter().filter(|jwk| {
        let use_ok = matches!(
            jwk.common.public_key_use,
            None | Some(PublicKeyUse::Signature)
        );
        let alg_ok = jwk
            .common
            .key_algorithm
            .is_none_or(|ka| key_algorithm_matches(ka, alg));
        use_ok && alg_ok && key_family_matches(&jwk.algorithm, alg)
    });
    match kid {
        Some(target_kid) => candidates.find(|jwk| jwk.common.key_id.as_deref() == Some(target_kid)),
        None => candidates.next(),
    }
}

#[derive(Deserialize)]
struct RawJwkSet {
    keys: Vec<Value>,
}

/// Parse a JWKS JSON document while tolerating unrelated non-signing keys
/// (such as encryption keys with JWE `alg` values outside `jsonwebtoken`'s
/// `KeyAlgorithm` enum). Malformed JSON or a missing `keys` array still fails.
pub(crate) fn parse_jwks(text: &str) -> Result<JwkSet, &'static str> {
    let raw: RawJwkSet = serde_json::from_str(text).map_err(|_| CAUSE_JWKS_INVALID)?;
    let keys = raw
        .keys
        .into_iter()
        .filter_map(|entry| serde_json::from_value::<Jwk>(entry).ok())
        .collect();
    Ok(JwkSet { keys })
}

/// Fetch a fresh JWKS from `jwks_uri` over the admitted no-redirect HTTP client,
/// preserving the non-secret failure class (HTTP status, timeout, connect, body
/// limit, client init, invalid JWKS) in both the returned cause and warning log.
pub(crate) async fn fetch_jwks(
    jwks_uri: &str,
    counting: _http::CallCounting<'_>,
) -> Result<JwkSet, String> {
    if !instrukt_core::config::mcp_address_admitted(jwks_uri) {
        tracing::warn!(
            event = "mcp_jwks_fetch_failed",
            class = "unadmitted_address",
            "key set fetch failed"
        );
        return Err(CAUSE_JWKS_UNADMITTED.to_owned());
    }
    let http_client = _http::client(
        jwks_uri,
        Duration::from_secs(10),
        Duration::from_secs(20),
        false,
    )
    .map_err(|_| {
        tracing::warn!(
            event = "mcp_jwks_fetch_failed",
            class = "client_init",
            "key set fetch failed"
        );
        "key set fetch failed (client initialization)".to_owned()
    })?;
    let (status, text) = _http::get_json_text_classified(&http_client, jwks_uri, None, counting)
        .await
        .map_err(|err| {
            tracing::warn!(
                event = "mcp_jwks_fetch_failed",
                class = err.class(),
                "key set fetch failed"
            );
            format!("key set fetch failed ({})", err.detail())
        })?;
    if status != 200 {
        tracing::warn!(
            event = "mcp_jwks_fetch_failed",
            class = "http_status",
            status,
            "key set fetch failed"
        );
        return Err(format!("key set endpoint returned HTTP {status}"));
    }
    parse_jwks(&text).map_err(|cause| {
        tracing::warn!(
            event = "mcp_jwks_fetch_failed",
            class = "invalid_jwks",
            "key set fetch failed"
        );
        cause.to_owned()
    })
}

pub(crate) fn map_jwt_error(err: &jsonwebtoken::errors::Error) -> &'static str {
    match err.kind() {
        ErrorKind::ExpiredSignature => CAUSE_EXPIRED,
        ErrorKind::ImmatureSignature => CAUSE_NOT_YET_VALID,
        ErrorKind::InvalidIssuer => CAUSE_ISSUER_MISMATCH,
        ErrorKind::InvalidAudience => CAUSE_AUDIENCE_MISMATCH,
        ErrorKind::InvalidSignature => CAUSE_INVALID_SIGNATURE,
        ErrorKind::InvalidAlgorithm
        | ErrorKind::InvalidAlgorithmName
        | ErrorKind::MissingAlgorithm => CAUSE_UNSUPPORTED_ALG,
        _ => CAUSE_INVALID_CLAIMS,
    }
}

#[derive(Deserialize)]
struct TokenEndpointClaims {
    iss: String,
    sub: String,
    #[serde(default)]
    nonce: Option<String>,
}

/// Verify a token-endpoint ID token against an already-fetched `jwks`.
///
/// When `allowed_algorithms` is `Some`, restricts the header algorithm to the
/// pinned list intersected with the supported asymmetric set. When `None`,
/// admits the full supported asymmetric set.
pub(crate) fn verify_token_endpoint_with_jwks(
    id_token: &str,
    issuer: &str,
    client_id: &str,
    allowed_algorithms: Option<&[String]>,
    expected_nonce: Option<&str>,
    jwks: &JwkSet,
) -> Result<VerifiedIdToken, &'static str> {
    let header = decode_header(id_token).map_err(|_| CAUSE_INVALID_HEADER)?;
    let alg = header.alg;
    if !is_supported_asymmetric_alg(alg) {
        return Err(CAUSE_UNSUPPORTED_ALG);
    }
    if let Some(pinned) = allowed_algorithms {
        let permitted = pinned
            .iter()
            .filter_map(|name| parse_supported_asymmetric_alg(name))
            .any(|allowed| allowed == alg);
        if !permitted {
            return Err(CAUSE_UNSUPPORTED_ALG);
        }
    }

    let jwk = select_signing_jwk(jwks, alg, header.kid.as_deref()).ok_or(CAUSE_NO_SIGNING_KEY)?;
    let decoding_key = DecodingKey::from_jwk(jwk).map_err(|_| CAUSE_INVALID_JWK)?;

    // Single-algorithm `Validation` avoids `jsonwebtoken`'s cross-family check
    // rejecting valid tokens when a JWKS holds both RSA and EC signing keys.
    let mut validation = Validation::new(alg);
    validation.leeway = ID_TOKEN_CLOCK_SKEW_SECS;
    validation.validate_exp = true;
    validation.validate_nbf = true;
    validation.validate_aud = true;
    validation.set_issuer(&[issuer]);
    validation.set_audience(&[client_id]);
    validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);

    let claims = decode::<TokenEndpointClaims>(id_token, &decoding_key, &validation)
        .map_err(|err| map_jwt_error(&err))?
        .claims;

    if claims.iss != issuer {
        return Err(CAUSE_ISSUER_MISMATCH);
    }
    if claims.sub.trim().is_empty() {
        return Err(CAUSE_MISSING_SUB);
    }
    if let Some(expected) = expected_nonce
        && claims.nonce.as_deref() != Some(expected)
    {
        return Err(CAUSE_NONCE_MISMATCH);
    }

    Ok(VerifiedIdToken {
        iss: claims.iss,
        sub: claims.sub,
    })
}

/// Fetch a fresh JWKS from `jwks_uri` and verify a token-endpoint ID token
/// under the unified 8-algorithm asymmetric set.
pub(crate) async fn verify_token_endpoint_id_token(
    id_token: &str,
    issuer: &str,
    client_id: &str,
    jwks_uri: &str,
    expected_nonce: Option<&str>,
    counting: _http::CallCounting<'_>,
) -> Result<VerifiedIdToken, String> {
    let header = decode_header(id_token).map_err(|_| CAUSE_INVALID_HEADER.to_owned())?;
    if !is_supported_asymmetric_alg(header.alg) {
        return Err(CAUSE_UNSUPPORTED_ALG.to_owned());
    }
    let jwks = fetch_jwks(jwks_uri, counting).await?;
    verify_token_endpoint_with_jwks(id_token, issuer, client_id, None, expected_nonce, &jwks)
        .map_err(str::to_owned)
}

/// Synchronous helper verifying a token-endpoint ID token against `jwks_uri`.
pub(crate) fn verify_token_endpoint_sync(
    id_token: &str,
    issuer: &str,
    client_id: &str,
    jwks_uri: Option<&str>,
    expected_nonce: Option<&str>,
    counting: _http::CallCounting<'_>,
) -> Result<VerifiedIdToken, String> {
    let jwks_uri = jwks_uri.ok_or_else(|| "OpenID Provider metadata omits jwks_uri".to_owned())?;
    if !instrukt_core::config::mcp_address_admitted(jwks_uri) {
        return Err("OIDC endpoint address is not admitted".into());
    }
    _http::run_async(jwks_uri, async {
        verify_token_endpoint_id_token(
            id_token,
            issuer,
            client_id,
            jwks_uri,
            expected_nonce,
            counting,
        )
        .await
    })
    .map_err(|e| e.to_string())?
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    Single(String),
    Multiple(Vec<String>),
}

impl Audience {
    fn contains(&self, expected: &str) -> bool {
        match self {
            Self::Single(s) => s == expected,
            Self::Multiple(list) => list.iter().any(|s| s == expected),
        }
    }

    fn is_multiple(&self) -> bool {
        matches!(self, Self::Multiple(list) if list.len() > 1)
    }
}

#[derive(Deserialize)]
struct SignedReturnClaims {
    iss: String,
    sub: String,
    aud: Audience,
    #[serde(default)]
    azp: Option<String>,
    iat: i64,
    #[serde(default)]
    nonce: Option<String>,
    #[serde(default)]
    c_hash: Option<String>,
}

fn alg_permitted_by_pin(alg: Algorithm, pinned: &[String]) -> bool {
    is_supported_asymmetric_alg(alg)
        && pinned
            .iter()
            .filter_map(|name| parse_supported_asymmetric_alg(name))
            .any(|allowed| allowed == alg)
}

/// Compute the OpenID Connect Core §3.3.2.11 `c_hash` for `code` under `alg`:
/// left-most half of the JWS hash digest, base64url-encoded without padding.
pub(crate) fn compute_c_hash(alg: Algorithm, code: &str) -> Option<String> {
    let (digest, half_len) = match alg {
        Algorithm::RS256 | Algorithm::PS256 | Algorithm::ES256 => (
            ring::digest::digest(&ring::digest::SHA256, code.as_bytes()),
            16,
        ),
        Algorithm::RS384 | Algorithm::PS384 | Algorithm::ES384 => (
            ring::digest::digest(&ring::digest::SHA384, code.as_bytes()),
            24,
        ),
        Algorithm::RS512 | Algorithm::PS512 => (
            ring::digest::digest(&ring::digest::SHA512, code.as_bytes()),
            32,
        ),
        _ => return None,
    };
    Some(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&digest.as_ref()[..half_len]))
}

/// Verify a front-channel signed-return ID token against an already-fetched `jwks`.
pub(crate) fn verify_signed_return_with_jwks(
    id_token: &str,
    expect: &SignedReturnExpectation<'_>,
    jwks: &JwkSet,
) -> Result<VerifiedIdToken, &'static str> {
    let header = decode_header(id_token).map_err(|_| CAUSE_INVALID_HEADER)?;
    let alg = header.alg;
    if !alg_permitted_by_pin(alg, expect.allowed_algorithms) {
        return Err(CAUSE_UNSUPPORTED_ALG);
    }

    let jwk = select_signing_jwk(jwks, alg, header.kid.as_deref()).ok_or(CAUSE_NO_SIGNING_KEY)?;
    let decoding_key = DecodingKey::from_jwk(jwk).map_err(|_| CAUSE_INVALID_JWK)?;

    let mut validation = Validation::new(alg);
    validation.leeway = ID_TOKEN_CLOCK_SKEW_SECS;
    validation.validate_exp = true;
    validation.validate_nbf = true;
    validation.validate_aud = true;
    validation.set_issuer(&[expect.issuer]);
    validation.set_audience(&[expect.client_id]);
    validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);

    let claims = decode::<SignedReturnClaims>(id_token, &decoding_key, &validation)
        .map_err(|err| map_jwt_error(&err))?
        .claims;

    if claims.iss != expect.issuer {
        return Err(CAUSE_ISSUER_MISMATCH);
    }
    if !claims.aud.contains(expect.client_id) {
        return Err(CAUSE_AUDIENCE_MISMATCH);
    }
    if claims.sub.trim().is_empty() {
        return Err(CAUSE_MISSING_SUB);
    }
    if claims.aud.is_multiple() && claims.azp.as_deref() != Some(expect.client_id) {
        return Err(CAUSE_AZP_MISMATCH);
    }
    if let Some(ref azp) = claims.azp
        && azp != expect.client_id
    {
        return Err(CAUSE_AZP_MISMATCH);
    }
    let min_iat = expect
        .sign_in_started_at
        .saturating_sub(ID_TOKEN_CLOCK_SKEW_SECS as i64);
    if claims.iat < min_iat {
        return Err(CAUSE_ISSUED_BEFORE_SIGN_IN);
    }
    if claims.nonce.as_deref() != Some(expect.expected_nonce) {
        return Err(CAUSE_NONCE_MISMATCH);
    }
    let Some(actual_c_hash) = claims.c_hash.as_deref() else {
        return Err(CAUSE_MISSING_C_HASH);
    };
    let expected_c_hash = compute_c_hash(alg, expect.code).ok_or(CAUSE_UNSUPPORTED_ALG)?;
    // Best-effort constant-time comparison via `subtle::ConstantTimeEq`.
    if !bool::from(expected_c_hash.as_bytes().ct_eq(actual_c_hash.as_bytes())) {
        return Err(CAUSE_C_HASH_MISMATCH);
    }

    Ok(VerifiedIdToken {
        iss: claims.iss,
        sub: claims.sub,
    })
}

/// Fetch a fresh JWKS from the pinned `jwks_uri` and verify a front-channel
/// signed-return ID token, returning the verified identity alongside the
/// fetched `JwkSet` so post-exchange verification can reuse the same key set.
pub(crate) async fn fetch_and_verify_signed_return(
    id_token: &str,
    jwks_uri: &str,
    expect: &SignedReturnExpectation<'_>,
    counting: _http::CallCounting<'_>,
) -> Result<(VerifiedIdToken, JwkSet), String> {
    let header = decode_header(id_token).map_err(|_| CAUSE_INVALID_HEADER.to_owned())?;
    if !alg_permitted_by_pin(header.alg, expect.allowed_algorithms) {
        return Err(CAUSE_UNSUPPORTED_ALG.to_owned());
    }
    let jwks = fetch_jwks(jwks_uri, counting).await?;
    let verified =
        verify_signed_return_with_jwks(id_token, expect, &jwks).map_err(str::to_owned)?;
    Ok((verified, jwks))
}

#[cfg(test)]
mod tests {
    use jsonwebtoken::{EncodingKey, Header, encode};
    use ring::rand::SystemRandom;
    use ring::signature::{
        ECDSA_P256_SHA256_FIXED_SIGNING, ECDSA_P384_SHA384_FIXED_SIGNING, EcdsaKeyPair,
        Ed25519KeyPair, KeyPair,
    };
    use serde_json::json;

    use super::*;

    // Throwaway test-only RSA-2048 keypair (never used outside unit tests).
    const TEST_RSA_N: &str = "7XAzXjU-lACQBpo3alM6M2OBitfPeACVJJWkqfDk-zoZo2N7hn6Y6SLe-jhrsayUNclPPjaQm9Ui6xNZuETwLj4CC2NSXt-xtGYh0LMR8jZDuerqBQacPIW7rt2HI8Bm2m_yYaoMlzuXEAagHVyYk5GRdaKePvfsRD_UdDtepamlmm7j_piArx8rtbuR4Ros00-jdi1PzTkPYIW-GqrvsykFb8dmoR2jOgaEDTOo1fjnWyuXZRpYXvFtdZvHS0ajdby0YSWCzYJH4A9YMTxz9kjRT3LbEx2iAQTuCbnUtgwq8_KeLTPlsCPm50RlOnF_8B7uSPHVGL1yZxXHKBMniw";
    const TEST_RSA_E: &str = "AQAB";
    const TEST_RSA_PEM: &str = "\
-----BEGIN PRIVATE KEY-----
MIIEvwIBADANBgkqhkiG9w0BAQEFAASCBKkwggSlAgEAAoIBAQDtcDNeNT6UAJAG
mjdqUzozY4GK1894AJUklaSp8OT7OhmjY3uGfpjpIt76OGuxrJQ1yU8+NpCb1SLr
E1m4RPAuPgILY1Je37G0ZiHQsxHyNkO56uoFBpw8hbuu3YcjwGbab/JhqgyXO5cQ
BqAdXJiTkZF1op4+9+xEP9R0O16lqaWabuP+mICvHyu1u5HhGizTT6N2LU/NOQ9g
hb4aqu+zKQVvx2ahHaM6BoQNM6jV+OdbK5dlGlhe8W11m8dLRqN1vLRhJYLNgkfg
D1gxPHP2SNFPctsTHaIBBO4JudS2DCrz8p4tM+WwI+bnRGU6cX/wHu5I8dUYvXJn
FccoEyeLAgMBAAECggEACp9ebPSM3Co6R1FW8VbP38Sv4vpMud2sznozZ7bzR5oN
05V7zUSUqrl4qFEl4EkMSGu9M9dVGOOsMEApX2kWJbt4c/H5mW0AkkWPdbrNLrzm
wsaTua3WB48kGmqmxR6ye0tO2Le24H02AO2K9EVUPiXhEBY6Zi7JTzRb2OdfEKI0
SFZ0Lqw9z6MIqiyGr+/9soxE0GK3UkfLHaXbaEWJYRos136uGPjnZFLVCVj7WOA6
cocYIPorXPN5/0P249qQBEd4YIeMzM56ND7nnhqGSdzq7zQ0G3QXQT+znOXBTlb2
1rBmU4gQNQ3XjeuqCz5waN+9OuXbmjYc6GswVj+dgQKBgQD+UdEeXnV5N42caQrJ
MGNb2dkI0jD1M4jqHx2YqAhuP1BSoXynlSmMLa2k/ad0f3HSCLJo6kRWyi2AHI8e
BS/Serr4vwXxDllrtTx18MjyJ9TrubK1nzSc7Poxt6DR4dpZx3QXuGpkVJnjFVGf
kUgYxSI/BMmylFbKUAAbEdd0ewKBgQDvAdQ1ouTSCuDQJ5DtUi7QwLaSjPnvSy8m
htKTRowCcco1oO5nw77459S8eCV24epUS7P5CdPhhuWMBFwaGOi6B/lLLMgkDRr5
9wm6WWj+zdLStwEquLHzf7OyfUkD3kybPrjC4eTFA7LS8iXEAocIO2OHkh58nhiA
Z2dUpiDUMQKBgQDsq709UtBl3yIFBegItOQyLTiBsgHnnm7y2cQUNYOq/XbFfwzf
c7u3fSbUnU2B57xHptpJMoIodnwDdhBl8pO/f4GSTUq9OwpSZtX+N/b5C8JlIGpE
BQXUZ+Cp9eZOi61E0Y2jKXaxKd4P6t4L7gq3KnWlSdJeQxfFrM98YY0tEwKBgQCR
4xjoIGTxfKhbBjulUIu46ljGvXx1vvup1ZPFR8OAXnqiH3hGKCpyfffRjri3hxBk
oczaD1CgkZmdzK93UosDuohFhbEoqEM2Hr92WssG9RVhf0kcDZ65VdKW+XhO/yrd
e/yFICNmymol7p50tWI8+Rs4jk1DnbCw9+0Ps1PIkQKBgQCjHSZjVL55reTMUH0W
E5/ExBloBsci7+tcBom6y5PcweShW+UY3P9Xi0ugqa/QqGMD6wzltJGJQxiBILH4
eDfv5In6mvk1qQV1oJNiA7EGGWOjAGWPk1mUL5SvybKpFPQX20ZiawzGd2QkbqOy
g4JoLMbCV58vgEuvphdo2Y6tZA==
-----END PRIVATE KEY-----";

    fn ec_p256_fixture(kid: &str) -> (EncodingKey, Value) {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let kp = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng)
            .unwrap();
        let pub_bytes = kp.public_key().as_ref();
        let x = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&pub_bytes[1..33]);
        let y = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&pub_bytes[33..65]);
        let jwk = json!({
            "kty": "EC",
            "crv": "P-256",
            "use": "sig",
            "alg": "ES256",
            "kid": kid,
            "x": x,
            "y": y,
        });
        (EncodingKey::from_ec_der(pkcs8.as_ref()), jwk)
    }

    fn ec_p384_fixture(kid: &str) -> (EncodingKey, Value) {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P384_SHA384_FIXED_SIGNING, &rng).unwrap();
        let kp = EcdsaKeyPair::from_pkcs8(&ECDSA_P384_SHA384_FIXED_SIGNING, pkcs8.as_ref(), &rng)
            .unwrap();
        let pub_bytes = kp.public_key().as_ref();
        let x = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&pub_bytes[1..49]);
        let y = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&pub_bytes[49..97]);
        let jwk = json!({
            "kty": "EC",
            "crv": "P-384",
            "use": "sig",
            "alg": "ES384",
            "kid": kid,
            "x": x,
            "y": y,
        });
        (EncodingKey::from_ec_der(pkcs8.as_ref()), jwk)
    }

    fn rsa_jwk(kid: &str, use_val: &str, alg: Option<&str>) -> Value {
        let mut obj = json!({
            "kty": "RSA",
            "use": use_val,
            "kid": kid,
            "n": TEST_RSA_N,
            "e": TEST_RSA_E,
        });
        if let Some(a) = alg {
            obj["alg"] = json!(a);
        }
        obj
    }

    fn mixed_jwks() -> (EncodingKey, EncodingKey, EncodingKey, JwkSet) {
        let rsa_enc = EncodingKey::from_rsa_pem(TEST_RSA_PEM.as_bytes()).unwrap();
        let (p256_enc, p256_jwk) = ec_p256_fixture("ec-256");
        let (p384_enc, p384_jwk) = ec_p384_fixture("ec-384");
        let jwks = parse_jwks(
            &json!({"keys": [
                rsa_jwk("enc-key", "enc", Some("RSA-OAEP-256")),
                {
                    "kty": "RSA",
                    "use": "enc",
                    "alg": "RSA-OAEP-512",
                    "kid": "unknown-jwe-enc",
                    "n": TEST_RSA_N,
                    "e": TEST_RSA_E,
                },
                rsa_jwk("rsa-ps256", "sig", Some("PS256")),
                rsa_jwk("rsa-any", "sig", None),
                p256_jwk,
                p384_jwk,
            ]})
            .to_string(),
        )
        .unwrap();
        (rsa_enc, p256_enc, p384_enc, jwks)
    }

    fn single_rsa_fixture() -> (EncodingKey, JwkSet, Header) {
        let rsa_enc = EncodingKey::from_rsa_pem(TEST_RSA_PEM.as_bytes()).unwrap();
        let jwks = parse_jwks(&json!({"keys": [rsa_jwk("k1", "sig", None)]}).to_string()).unwrap();
        let mut hdr = Header::new(Algorithm::RS256);
        hdr.kid = Some("k1".into());
        (rsa_enc, jwks, hdr)
    }

    fn signed_return_claims(alg: Algorithm, now: i64, code: &str, nonce: &str) -> Value {
        json!({
            "iss": "https://id.example",
            "sub": "user-42",
            "aud": "client-1",
            "exp": now + 300,
            "iat": now,
            "nonce": nonce,
            "c_hash": compute_c_hash(alg, code).unwrap(),
        })
    }

    fn signed_return_expect<'a>(
        algs: &'a [String],
        nonce: &'a str,
        code: &'a str,
        started_at: i64,
    ) -> SignedReturnExpectation<'a> {
        SignedReturnExpectation {
            issuer: "https://id.example",
            client_id: "client-1",
            allowed_algorithms: algs,
            expected_nonce: nonce,
            code,
            sign_in_started_at: started_at,
        }
    }

    #[test]
    fn parse_supported_asymmetric_alg_accepts_ps256() {
        assert_eq!(
            parse_supported_asymmetric_alg("PS256"),
            Some(Algorithm::PS256)
        );
    }

    #[test]
    fn parse_supported_asymmetric_alg_rejects_symmetric_hs256() {
        assert_eq!(parse_supported_asymmetric_alg("HS256"), None);
    }

    #[test]
    fn parse_supported_asymmetric_alg_rejects_eddsa() {
        assert_eq!(parse_supported_asymmetric_alg("EdDSA"), None);
    }

    #[test]
    fn parse_supported_asymmetric_alg_rejects_es512() {
        assert_eq!(parse_supported_asymmetric_alg("ES512"), None);
    }

    #[test]
    fn select_signing_jwk_excludes_encryption_key() {
        let (_, _, _, jwks) = mixed_jwks();
        assert!(select_signing_jwk(&jwks, Algorithm::RS256, Some("enc-key")).is_none());
    }

    #[test]
    fn select_signing_jwk_excludes_mismatched_jwk_alg() {
        let (_, _, _, jwks) = mixed_jwks();
        assert!(select_signing_jwk(&jwks, Algorithm::RS256, Some("rsa-ps256")).is_none());
    }

    #[test]
    fn select_signing_jwk_selects_matching_rsa_key_without_alg_claim() {
        let (_, _, _, jwks) = mixed_jwks();
        assert_eq!(
            select_signing_jwk(&jwks, Algorithm::RS256, None)
                .and_then(|k| k.common.key_id.as_deref()),
            Some("rsa-any")
        );
    }

    #[test]
    fn select_signing_jwk_excludes_mismatched_ec_curve() {
        let (_, _, _, jwks) = mixed_jwks();
        assert!(select_signing_jwk(&jwks, Algorithm::ES384, Some("ec-256")).is_none());
    }

    #[test]
    fn select_signing_jwk_selects_matching_p384_key_for_es384() {
        let (_, _, _, jwks) = mixed_jwks();
        assert_eq!(
            select_signing_jwk(&jwks, Algorithm::ES384, Some("ec-384"))
                .and_then(|k| k.common.key_id.as_deref()),
            Some("ec-384")
        );
    }

    #[test]
    fn token_endpoint_verifier_accepts_ps256_when_unpinned() {
        let now = jiff::Timestamp::now().as_second();
        let claims = json!({
            "iss": "https://id.example",
            "sub": "user-1",
            "aud": "client-1",
            "exp": now + 300,
            "nonce": "nonce-1",
        });
        let mut header = Header::new(Algorithm::PS256);
        header.kid = Some("rsa-ps256".into());
        let enc = EncodingKey::from_rsa_pem(TEST_RSA_PEM.as_bytes()).unwrap();
        let token = encode(&header, &claims, &enc).unwrap();
        let jwks =
            parse_jwks(&json!({"keys": [rsa_jwk("rsa-ps256", "sig", Some("PS256"))]}).to_string())
                .unwrap();

        let verified = verify_token_endpoint_with_jwks(
            &token,
            "https://id.example",
            "client-1",
            None,
            Some("nonce-1"),
            &jwks,
        )
        .unwrap();
        assert_eq!(verified.iss, "https://id.example");
        assert_eq!(verified.sub, "user-1");
    }

    #[test]
    fn token_endpoint_verifier_rejects_alg_outside_pinned_list() {
        let now = jiff::Timestamp::now().as_second();
        let claims = json!({
            "iss": "https://id.example",
            "sub": "user-1",
            "aud": "client-1",
            "exp": now + 300,
        });
        let mut header = Header::new(Algorithm::PS256);
        header.kid = Some("rsa-ps256".into());
        let enc = EncodingKey::from_rsa_pem(TEST_RSA_PEM.as_bytes()).unwrap();
        let token = encode(&header, &claims, &enc).unwrap();
        let jwks =
            parse_jwks(&json!({"keys": [rsa_jwk("rsa-ps256", "sig", Some("PS256"))]}).to_string())
                .unwrap();
        let pinned = vec!["RS256".to_owned()];

        assert_eq!(
            verify_token_endpoint_with_jwks(
                &token,
                "https://id.example",
                "client-1",
                Some(&pinned),
                None,
                &jwks,
            )
            .unwrap_err(),
            CAUSE_UNSUPPORTED_ALG
        );
    }

    #[test]
    fn token_endpoint_verifier_rejects_eddsa() {
        let now = jiff::Timestamp::now().as_second();
        let rng = SystemRandom::new();
        let ed_pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let ed_kp = Ed25519KeyPair::from_pkcs8(ed_pkcs8.as_ref()).unwrap();
        let x =
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(ed_kp.public_key().as_ref());
        let jwks = parse_jwks(
            &json!({"keys": [
                {"kty": "OKP", "crv": "Ed25519", "use": "sig", "alg": "EdDSA", "kid": "ed-1", "x": x},
            ]})
            .to_string(),
        )
        .unwrap();
        let claims = json!({
            "iss": "https://id.example",
            "sub": "user-1",
            "aud": "client-1",
            "exp": now + 300,
        });
        let mut ed_hdr = Header::new(Algorithm::EdDSA);
        ed_hdr.kid = Some("ed-1".into());
        let ed_tok = encode(
            &ed_hdr,
            &claims,
            &EncodingKey::from_ed_der(ed_pkcs8.as_ref()),
        )
        .unwrap();

        assert_eq!(
            verify_token_endpoint_with_jwks(
                &ed_tok,
                "https://id.example",
                "client-1",
                None,
                None,
                &jwks
            )
            .unwrap_err(),
            CAUSE_UNSUPPORTED_ALG
        );
    }

    #[test]
    fn token_endpoint_verifier_rejects_hs256() {
        let now = jiff::Timestamp::now().as_second();
        let (_, jwks, _) = single_rsa_fixture();
        let claims = json!({
            "iss": "https://id.example",
            "sub": "user-1",
            "aud": "client-1",
            "exp": now + 300,
        });
        let hs_tok = encode(
            &Header::new(Algorithm::HS256),
            &claims,
            &EncodingKey::from_secret(b"01234567890123456789012345678901").unwrap(),
        )
        .unwrap();

        assert_eq!(
            verify_token_endpoint_with_jwks(
                &hs_tok,
                "https://id.example",
                "client-1",
                None,
                None,
                &jwks
            )
            .unwrap_err(),
            CAUSE_UNSUPPORTED_ALG
        );
    }

    #[test]
    fn token_endpoint_verifier_rejects_array_issuer() {
        let now = jiff::Timestamp::now().as_second();
        let (rsa_enc, jwks, rsa_hdr) = single_rsa_fixture();
        let array_iss_claims = json!({
            "iss": ["https://id.example"],
            "sub": "user-1",
            "aud": "client-1",
            "exp": now + 300,
        });
        let array_iss_tok = encode(&rsa_hdr, &array_iss_claims, &rsa_enc).unwrap();

        assert_eq!(
            verify_token_endpoint_with_jwks(
                &array_iss_tok,
                "https://id.example",
                "client-1",
                None,
                None,
                &jwks
            )
            .unwrap_err(),
            CAUSE_INVALID_CLAIMS
        );
    }

    #[test]
    fn token_endpoint_verifier_rejects_malformed_nbf_claim() {
        let now = jiff::Timestamp::now().as_second();
        let (rsa_enc, jwks, rsa_hdr) = single_rsa_fixture();
        let claims = json!({
            "iss": "https://id.example",
            "sub": "user-1",
            "aud": "client-1",
            "exp": now + 300,
            "nbf": "9999999999",
        });
        let tok = encode(&rsa_hdr, &claims, &rsa_enc).unwrap();

        assert_eq!(
            verify_token_endpoint_with_jwks(
                &tok,
                "https://id.example",
                "client-1",
                None,
                None,
                &jwks
            )
            .unwrap_err(),
            CAUSE_INVALID_CLAIMS
        );
    }

    #[test]
    fn compute_c_hash_sha256_matches_left_half_vector() {
        // Independent SHA-256("abc") left 128 bits base64url (no pad).
        assert_eq!(
            compute_c_hash(Algorithm::RS256, "abc").as_deref(),
            Some("ungWv48Bz-pBQUDeXa4iIw")
        );
    }

    #[test]
    fn compute_c_hash_sha384_matches_left_half_vector() {
        // Independent SHA-384("abc") left 192 bits base64url (no pad).
        assert_eq!(
            compute_c_hash(Algorithm::ES384, "abc").as_deref(),
            Some("ywB1P0WjXou1oD1pmsZQBycsMqsO3tFj")
        );
    }

    #[test]
    fn compute_c_hash_sha512_matches_left_half_vector() {
        // Independent SHA-512("abc") left 256 bits base64url (no pad).
        assert_eq!(
            compute_c_hash(Algorithm::PS512, "abc").as_deref(),
            Some("3a81oZNherrMQXNJriBBMRLm-k6JqX6iCp7u5ktV05o")
        );
    }

    #[test]
    fn compute_c_hash_rejects_unsupported_algorithm() {
        assert_eq!(compute_c_hash(Algorithm::EdDSA, "abc"), None);
    }

    #[test]
    fn signed_return_verifier_accepts_rs256_in_mixed_jwks() {
        let now = jiff::Timestamp::now().as_second();
        let (rsa_enc, _, _, jwks) = mixed_jwks();
        let algs = vec!["RS256".into(), "ES256".into()];
        let expect = signed_return_expect(&algs, "nonce-rs", "code-rs", now);
        let mut hdr = Header::new(Algorithm::RS256);
        hdr.kid = Some("rsa-any".into());
        let tok = encode(
            &hdr,
            &signed_return_claims(Algorithm::RS256, now, "code-rs", "nonce-rs"),
            &rsa_enc,
        )
        .unwrap();

        let verified = verify_signed_return_with_jwks(&tok, &expect, &jwks).unwrap();
        assert_eq!(verified.iss, "https://id.example");
        assert_eq!(verified.sub, "user-42");
    }

    #[test]
    fn signed_return_verifier_accepts_es256_in_mixed_jwks() {
        let now = jiff::Timestamp::now().as_second();
        let (_, p256_enc, _, jwks) = mixed_jwks();
        let algs = vec!["RS256".into(), "ES256".into()];
        let expect = signed_return_expect(&algs, "nonce-ec", "code-ec", now);
        let mut hdr = Header::new(Algorithm::ES256);
        hdr.kid = Some("ec-256".into());
        let tok = encode(
            &hdr,
            &signed_return_claims(Algorithm::ES256, now, "code-ec", "nonce-ec"),
            &p256_enc,
        )
        .unwrap();

        let verified = verify_signed_return_with_jwks(&tok, &expect, &jwks).unwrap();
        assert_eq!(verified.iss, "https://id.example");
        assert_eq!(verified.sub, "user-42");
    }

    #[test]
    fn signed_return_verifier_accepts_es384_in_mixed_jwks() {
        let now = jiff::Timestamp::now().as_second();
        let (_, _, p384_enc, jwks) = mixed_jwks();
        let algs = vec!["ES384".into()];
        let expect = signed_return_expect(&algs, "nonce-384", "code-384", now);
        let mut hdr = Header::new(Algorithm::ES384);
        hdr.kid = Some("ec-384".into());
        let tok = encode(
            &hdr,
            &signed_return_claims(Algorithm::ES384, now, "code-384", "nonce-384"),
            &p384_enc,
        )
        .unwrap();

        let verified = verify_signed_return_with_jwks(&tok, &expect, &jwks).unwrap();
        assert_eq!(verified.iss, "https://id.example");
        assert_eq!(verified.sub, "user-42");
    }

    #[test]
    fn signed_return_verifier_accepts_iat_within_clock_skew_window() {
        let now = jiff::Timestamp::now().as_second();
        let (rsa_enc, jwks, hdr) = single_rsa_fixture();
        let algs = vec!["RS256".into()];
        let expect = signed_return_expect(&algs, "nonce-skew", "code-skew", now);
        let mut within = signed_return_claims(Algorithm::RS256, now, "code-skew", "nonce-skew");
        within["iat"] = json!(now - 55);
        let tok = encode(&hdr, &within, &rsa_enc).unwrap();
        assert!(verify_signed_return_with_jwks(&tok, &expect, &jwks).is_ok());
    }

    #[test]
    fn signed_return_verifier_rejects_iat_older_than_clock_skew_window() {
        let now = jiff::Timestamp::now().as_second();
        let (rsa_enc, jwks, hdr) = single_rsa_fixture();
        let algs = vec!["RS256".into()];
        let expect = signed_return_expect(&algs, "nonce-skew", "code-skew", now);
        let mut too_old = signed_return_claims(Algorithm::RS256, now, "code-skew", "nonce-skew");
        too_old["iat"] = json!(now - 61);
        let tok = encode(&hdr, &too_old, &rsa_enc).unwrap();
        assert_eq!(
            verify_signed_return_with_jwks(&tok, &expect, &jwks).unwrap_err(),
            CAUSE_ISSUED_BEFORE_SIGN_IN
        );
    }

    #[test]
    fn signed_return_verifier_rejects_multi_aud_without_azp() {
        let now = jiff::Timestamp::now().as_second();
        let (rsa_enc, jwks, hdr) = single_rsa_fixture();
        let algs = vec!["RS256".into()];
        let expect = signed_return_expect(&algs, "nonce-azp", "code-azp", now);
        let mut claims = signed_return_claims(Algorithm::RS256, now, "code-azp", "nonce-azp");
        claims["aud"] = json!(["client-1", "other-client"]);
        let tok = encode(&hdr, &claims, &rsa_enc).unwrap();
        assert_eq!(
            verify_signed_return_with_jwks(&tok, &expect, &jwks).unwrap_err(),
            CAUSE_AZP_MISMATCH
        );
    }

    #[test]
    fn signed_return_verifier_rejects_multi_aud_with_wrong_azp() {
        let now = jiff::Timestamp::now().as_second();
        let (rsa_enc, jwks, hdr) = single_rsa_fixture();
        let algs = vec!["RS256".into()];
        let expect = signed_return_expect(&algs, "nonce-azp", "code-azp", now);
        let mut claims = signed_return_claims(Algorithm::RS256, now, "code-azp", "nonce-azp");
        claims["aud"] = json!(["client-1", "other-client"]);
        claims["azp"] = json!("other-client");
        let tok = encode(&hdr, &claims, &rsa_enc).unwrap();
        assert_eq!(
            verify_signed_return_with_jwks(&tok, &expect, &jwks).unwrap_err(),
            CAUSE_AZP_MISMATCH
        );
    }

    #[test]
    fn signed_return_verifier_accepts_multi_aud_with_matching_azp() {
        let now = jiff::Timestamp::now().as_second();
        let (rsa_enc, jwks, hdr) = single_rsa_fixture();
        let algs = vec!["RS256".into()];
        let expect = signed_return_expect(&algs, "nonce-azp", "code-azp", now);
        let mut claims = signed_return_claims(Algorithm::RS256, now, "code-azp", "nonce-azp");
        claims["aud"] = json!(["client-1", "other-client"]);
        claims["azp"] = json!("client-1");
        let tok = encode(&hdr, &claims, &rsa_enc).unwrap();
        assert!(verify_signed_return_with_jwks(&tok, &expect, &jwks).is_ok());
    }

    #[test]
    fn signed_return_verifier_rejects_single_aud_with_wrong_azp() {
        let now = jiff::Timestamp::now().as_second();
        let (rsa_enc, jwks, hdr) = single_rsa_fixture();
        let algs = vec!["RS256".into()];
        let expect = signed_return_expect(&algs, "nonce-azp", "code-azp", now);
        let mut claims = signed_return_claims(Algorithm::RS256, now, "code-azp", "nonce-azp");
        claims["azp"] = json!("other-client");
        let tok = encode(&hdr, &claims, &rsa_enc).unwrap();
        assert_eq!(
            verify_signed_return_with_jwks(&tok, &expect, &jwks).unwrap_err(),
            CAUSE_AZP_MISMATCH
        );
    }

    #[test]
    fn signed_return_verifier_rejects_expired_token() {
        let now = jiff::Timestamp::now().as_second();
        let (rsa_enc, jwks, hdr) = single_rsa_fixture();
        let algs = vec!["RS256".into()];
        let expect = signed_return_expect(&algs, "nonce-time", "code-time", now);
        let mut claims = signed_return_claims(Algorithm::RS256, now, "code-time", "nonce-time");
        claims["exp"] = json!(now - 120);
        let tok = encode(&hdr, &claims, &rsa_enc).unwrap();
        assert_eq!(
            verify_signed_return_with_jwks(&tok, &expect, &jwks).unwrap_err(),
            CAUSE_EXPIRED
        );
    }

    #[test]
    fn signed_return_verifier_rejects_future_nbf_beyond_leeway() {
        let now = jiff::Timestamp::now().as_second();
        let (rsa_enc, jwks, hdr) = single_rsa_fixture();
        let algs = vec!["RS256".into()];
        let expect = signed_return_expect(&algs, "nonce-time", "code-time", now);
        let mut claims = signed_return_claims(Algorithm::RS256, now, "code-time", "nonce-time");
        claims["nbf"] = json!(now + 120);
        let tok = encode(&hdr, &claims, &rsa_enc).unwrap();
        assert_eq!(
            verify_signed_return_with_jwks(&tok, &expect, &jwks).unwrap_err(),
            CAUSE_NOT_YET_VALID
        );
    }

    #[test]
    fn signed_return_verifier_rejects_malformed_nbf_claim() {
        let now = jiff::Timestamp::now().as_second();
        let (rsa_enc, jwks, hdr) = single_rsa_fixture();
        let algs = vec!["RS256".into()];
        let nonce = now.to_string();
        let expect = signed_return_expect(&algs, &nonce, "code-time", now);
        let mut claims = signed_return_claims(Algorithm::RS256, now, "code-time", &nonce);
        claims["nbf"] = json!("9999999999");
        let tok = encode(&hdr, &claims, &rsa_enc).unwrap();
        assert_eq!(
            verify_signed_return_with_jwks(&tok, &expect, &jwks).unwrap_err(),
            CAUSE_INVALID_CLAIMS
        );
    }

    #[test]
    fn signed_return_verifier_rejects_missing_iat() {
        let now = jiff::Timestamp::now().as_second();
        let (rsa_enc, jwks, hdr) = single_rsa_fixture();
        let algs = vec!["RS256".into()];
        let expect = signed_return_expect(&algs, "nonce-time", "code-time", now);
        let mut claims = signed_return_claims(Algorithm::RS256, now, "code-time", "nonce-time");
        claims.as_object_mut().unwrap().remove("iat");
        let tok = encode(&hdr, &claims, &rsa_enc).unwrap();
        assert_eq!(
            verify_signed_return_with_jwks(&tok, &expect, &jwks).unwrap_err(),
            CAUSE_INVALID_CLAIMS
        );
    }

    #[test]
    fn signed_return_verifier_rejects_c_hash_mismatch_without_leaking_secrets() {
        let now = jiff::Timestamp::now().as_second();
        let code = "SENSITIVE_CODE_987654";
        let nonce = "SENSITIVE_NONCE_123456";
        let (rsa_enc, jwks, hdr) = single_rsa_fixture();
        let algs = vec!["RS256".into()];
        let expect = signed_return_expect(&algs, nonce, code, now);
        let claims = signed_return_claims(Algorithm::RS256, now, "other-code", nonce);
        let tok = encode(&hdr, &claims, &rsa_enc).unwrap();
        let err = verify_signed_return_with_jwks(&tok, &expect, &jwks).unwrap_err();
        assert_eq!(err, CAUSE_C_HASH_MISMATCH);
        assert!(!err.contains(code) && !err.contains(nonce) && !err.contains(&tok));
    }

    #[test]
    fn signed_return_verifier_rejects_missing_c_hash() {
        let now = jiff::Timestamp::now().as_second();
        let (rsa_enc, jwks, hdr) = single_rsa_fixture();
        let algs = vec!["RS256".into()];
        let expect = signed_return_expect(&algs, "nonce-1", "code-1", now);
        let mut claims = signed_return_claims(Algorithm::RS256, now, "code-1", "nonce-1");
        claims.as_object_mut().unwrap().remove("c_hash");
        let tok = encode(&hdr, &claims, &rsa_enc).unwrap();
        assert_eq!(
            verify_signed_return_with_jwks(&tok, &expect, &jwks).unwrap_err(),
            CAUSE_MISSING_C_HASH
        );
    }

    #[test]
    fn signed_return_verifier_rejects_nonce_mismatch() {
        let now = jiff::Timestamp::now().as_second();
        let (rsa_enc, jwks, hdr) = single_rsa_fixture();
        let algs = vec!["RS256".into()];
        let expect = signed_return_expect(&algs, "expected-nonce", "code-1", now);
        let claims = signed_return_claims(Algorithm::RS256, now, "code-1", "wrong-nonce");
        let tok = encode(&hdr, &claims, &rsa_enc).unwrap();
        assert_eq!(
            verify_signed_return_with_jwks(&tok, &expect, &jwks).unwrap_err(),
            CAUSE_NONCE_MISMATCH
        );
    }

    #[test]
    fn signed_return_verifier_rejects_missing_nonce() {
        let now = jiff::Timestamp::now().as_second();
        let (rsa_enc, jwks, hdr) = single_rsa_fixture();
        let algs = vec!["RS256".into()];
        let expect = signed_return_expect(&algs, "expected-nonce", "code-1", now);
        let mut claims = signed_return_claims(Algorithm::RS256, now, "code-1", "expected-nonce");
        claims.as_object_mut().unwrap().remove("nonce");
        let tok = encode(&hdr, &claims, &rsa_enc).unwrap();
        assert_eq!(
            verify_signed_return_with_jwks(&tok, &expect, &jwks).unwrap_err(),
            CAUSE_NONCE_MISMATCH
        );
    }

    #[test]
    fn signed_return_verifier_rejects_wrong_issuer() {
        let now = jiff::Timestamp::now().as_second();
        let (rsa_enc, jwks, hdr) = single_rsa_fixture();
        let algs = vec!["RS256".into()];
        let expect = signed_return_expect(&algs, "nonce-1", "code-1", now);
        let mut claims = signed_return_claims(Algorithm::RS256, now, "code-1", "nonce-1");
        claims["iss"] = json!("https://attacker.example");
        let tok = encode(&hdr, &claims, &rsa_enc).unwrap();
        assert_eq!(
            verify_signed_return_with_jwks(&tok, &expect, &jwks).unwrap_err(),
            CAUSE_ISSUER_MISMATCH
        );
    }

    #[test]
    fn signed_return_verifier_rejects_wrong_audience() {
        let now = jiff::Timestamp::now().as_second();
        let (rsa_enc, jwks, hdr) = single_rsa_fixture();
        let algs = vec!["RS256".into()];
        let expect = signed_return_expect(&algs, "nonce-1", "code-1", now);
        let mut claims = signed_return_claims(Algorithm::RS256, now, "code-1", "nonce-1");
        claims["aud"] = json!("other-client");
        let tok = encode(&hdr, &claims, &rsa_enc).unwrap();
        assert_eq!(
            verify_signed_return_with_jwks(&tok, &expect, &jwks).unwrap_err(),
            CAUSE_AUDIENCE_MISMATCH
        );
    }

    #[test]
    fn signed_return_verifier_rejects_alg_outside_pinned_list() {
        let now = jiff::Timestamp::now().as_second();
        let (rsa_enc, jwks, _) = single_rsa_fixture();
        let algs = vec!["RS256".into()];
        let expect = signed_return_expect(&algs, "nonce-1", "code-1", now);
        let mut ps_hdr = Header::new(Algorithm::PS256);
        ps_hdr.kid = Some("k1".into());
        let tok = encode(
            &ps_hdr,
            &signed_return_claims(Algorithm::PS256, now, "code-1", "nonce-1"),
            &rsa_enc,
        )
        .unwrap();
        assert_eq!(
            verify_signed_return_with_jwks(&tok, &expect, &jwks).unwrap_err(),
            CAUSE_UNSUPPORTED_ALG
        );
    }
}
