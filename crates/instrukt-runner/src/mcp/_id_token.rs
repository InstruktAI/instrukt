//! Shared OpenID Connect ID-token verification and the single-owner asymmetric
//! signing-algorithm vocabulary for MCP speaker sign-in (`mcp-access`).
//!
//! Serves both the token-endpoint ID token and (in the signed-return profile)
//! the front-channel authorization-response ID token on `jsonwebtoken` 9.3.1
//! over `ring`. Every failure maps to a closed static cause string containing
//! no token, claim, key, or URL text.

use std::time::Duration;

use jsonwebtoken::errors::ErrorKind;
use jsonwebtoken::jwk::{
    AlgorithmParameters, EllipticCurve, Jwk, JwkSet, KeyAlgorithm, PublicKeyUse,
};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use serde::Deserialize;
use serde_json::Value;

use super::_http;

/// Small clock-skew allowance for ID-token `exp`, `nbf`, and `iat` checks
/// (OpenID Connect Core 1.0 §3.1.3.7; matches `jsonwebtoken` 9.3.1 default).
pub(crate) const ID_TOKEN_CLOCK_SKEW_SECS: u64 = 60;

/// Single-owner closed set of supported asymmetric ID-token signing algorithms.
///
/// Explicitly excludes symmetric `HS*` algorithms as well as `EdDSA` (whose
/// `c_hash` digest depends on curve) and `ES512` (absent from `jsonwebtoken`
/// 9.3.1). Every discovery, pinning, and verification path consumes this set.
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
pub(crate) const CAUSE_JWKS_FETCH: &str = "key set fetch failed";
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

/// Verified issuer and subject extracted from an ID token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VerifiedIdToken {
    pub iss: String,
    pub sub: String,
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

/// Fetch a fresh JWKS from `jwks_uri` over the admitted no-redirect HTTP client.
pub(crate) async fn fetch_jwks(jwks_uri: &str) -> Result<JwkSet, &'static str> {
    if !instrukt_core::config::mcp_address_admitted(jwks_uri) {
        return Err(CAUSE_JWKS_UNADMITTED);
    }
    let http_client = _http::client(
        jwks_uri,
        Duration::from_secs(10),
        Duration::from_secs(20),
        false,
    )
    .map_err(|_| CAUSE_JWKS_FETCH)?;
    let (status, text) = _http::get_json_text(&http_client, jwks_uri, None)
        .await
        .map_err(|_| CAUSE_JWKS_FETCH)?;
    if status != 200 {
        return Err(CAUSE_JWKS_FETCH);
    }
    parse_jwks(&text)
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
) -> Result<VerifiedIdToken, &'static str> {
    let header = decode_header(id_token).map_err(|_| CAUSE_INVALID_HEADER)?;
    if !is_supported_asymmetric_alg(header.alg) {
        return Err(CAUSE_UNSUPPORTED_ALG);
    }
    let jwks = fetch_jwks(jwks_uri).await?;
    verify_token_endpoint_with_jwks(id_token, issuer, client_id, None, expected_nonce, &jwks)
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;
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

    #[test]
    fn supported_asymmetric_algs_admits_exact_eight_and_rejects_hs_eddsa_es512() {
        for name in [
            "RS256", "RS384", "RS512", "PS256", "PS384", "PS512", "ES256", "ES384",
        ] {
            assert!(
                parse_supported_asymmetric_alg(name).is_some(),
                "{name} must be supported"
            );
        }
        for rejected in ["HS256", "HS384", "HS512", "EdDSA", "ES512", "none", ""] {
            assert!(
                parse_supported_asymmetric_alg(rejected).is_none(),
                "{rejected} must be rejected"
            );
        }
    }

    #[test]
    fn select_signing_jwk_excludes_enc_and_mismatched_alg_in_mixed_jwks() {
        let (_, p256_jwk) = ec_p256_fixture("ec-1");
        let (_, p384_jwk) = ec_p384_fixture("ec-384");
        let jwks_json = json!({
            "keys": [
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
            ]
        })
        .to_string();
        let jwks = parse_jwks(&jwks_json).unwrap();

        // Encryption key is never chosen even when requested by kid or without kid.
        assert!(select_signing_jwk(&jwks, Algorithm::RS256, Some("enc-key")).is_none());
        // Mismatched JWK alg (`PS256` key for `RS256` token) is rejected.
        assert!(select_signing_jwk(&jwks, Algorithm::RS256, Some("rsa-ps256")).is_none());
        // Matching RSA key without JWK alg is accepted for RS256.
        assert_eq!(
            select_signing_jwk(&jwks, Algorithm::RS256, None)
                .and_then(|k| k.common.key_id.as_deref()),
            Some("rsa-any")
        );
        // Matching PS256 key is selected by kid.
        assert_eq!(
            select_signing_jwk(&jwks, Algorithm::PS256, Some("rsa-ps256"))
                .and_then(|k| k.common.key_id.as_deref()),
            Some("rsa-ps256")
        );
        // Curve mismatch (P-256 key for ES384) is rejected; P-384 key matches ES384.
        assert!(select_signing_jwk(&jwks, Algorithm::ES384, Some("ec-1")).is_none());
        assert_eq!(
            select_signing_jwk(&jwks, Algorithm::ES384, Some("ec-384"))
                .and_then(|k| k.common.key_id.as_deref()),
            Some("ec-384")
        );
    }

    #[test]
    fn token_endpoint_verifier_admits_ps256_unpinned_and_enforces_pinned_list() {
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

        // Unpinned (named_return / accepted): PS256 is admitted in the unified 8-alg set.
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

        // Pinned to RS256 only: PS256 token is rejected.
        let pinned = vec!["RS256".to_owned()];
        let err = verify_token_endpoint_with_jwks(
            &token,
            "https://id.example",
            "client-1",
            Some(&pinned),
            Some("nonce-1"),
            &jwks,
        )
        .unwrap_err();
        assert_eq!(err, CAUSE_UNSUPPORTED_ALG);
    }

    #[test]
    fn token_endpoint_verifier_rejects_eddsa_and_hs256_and_array_issuer() {
        let now = jiff::Timestamp::now().as_second();
        let rng = SystemRandom::new();
        let ed_pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let ed_kp = Ed25519KeyPair::from_pkcs8(ed_pkcs8.as_ref()).unwrap();
        let x =
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(ed_kp.public_key().as_ref());
        let jwks = parse_jwks(
            &json!({"keys": [
                {"kty": "OKP", "crv": "Ed25519", "use": "sig", "alg": "EdDSA", "kid": "ed-1", "x": x},
                rsa_jwk("rsa-1", "sig", Some("RS256")),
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

        let hs_tok = encode(
            &Header::new(Algorithm::HS256),
            &claims,
            &EncodingKey::from_secret(b"01234567890123456789012345678901"),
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

        // Array `iss` must fail deserialization under strict single-string `iss`.
        let array_iss_claims = json!({
            "iss": ["https://id.example"],
            "sub": "user-1",
            "aud": "client-1",
            "exp": now + 300,
        });
        let mut rsa_hdr = Header::new(Algorithm::RS256);
        rsa_hdr.kid = Some("rsa-1".into());
        let rsa_enc = EncodingKey::from_rsa_pem(TEST_RSA_PEM.as_bytes()).unwrap();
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
}
