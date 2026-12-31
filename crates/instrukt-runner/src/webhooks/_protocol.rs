//! Verification precedes decoding, always over original bytes.
use hmac::{Hmac, KeyInit, Mac};
use instrukt_core::config::{
    SigningSecrets, WebhookProtocol, WebhookSource, constant_time_secret_eq, webhook_domain,
    webhook_name,
};

use serde::Deserialize;
use serde_json::{Map, Value};
use sha2::Sha256;

/// Verify a static `Authorization: Bearer <token>` header against current and
/// previous secrets in constant time without short-circuiting or exposing
/// secret length.
pub(super) fn verify_bearer(authorization: Option<&str>, secrets: &SigningSecrets) -> bool {
    let Some((scheme, token)) = authorization.and_then(|raw| raw.split_once(' ')) else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("bearer") || token.is_empty() {
        return false;
    }
    // Evaluate both during rotation, independent of which one matches.
    let current = constant_time_secret_eq(token, &secrets.current);
    let previous = secrets
        .previous
        .as_deref()
        .is_some_and(|prev| constant_time_secret_eq(token, prev));
    current | previous
}

pub(super) fn verify(
    body: &[u8],
    signature: Option<&str>,
    secrets: &SigningSecrets,
    protocol: WebhookProtocol,
) -> bool {
    let Some(signature) = signature
        .and_then(|text| match protocol {
            WebhookProtocol::Native | WebhookProtocol::Github => text.strip_prefix("sha256="),
            WebhookProtocol::HmacSha256 => text.strip_prefix("sha256=").or(Some(text)),
            WebhookProtocol::Bearer => None,
        })
        .and_then(|text| hex::decode(text).ok())
        .filter(|bytes| bytes.len() == 32)
    else {
        return false;
    };
    let verifies = |secret: &str| {
        let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) else {
            return false;
        };
        mac.update(body);
        mac.verify_slice(&signature).is_ok()
    };
    // Evaluate both during rotation, independent of which one matches.
    let current = verifies(&secrets.current);
    let previous = secrets.previous.as_deref().is_some_and(verifies);
    current | previous
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Native {
    name: String,
    payload: Map<String, Value>,
}

pub(super) fn decode(
    source: &WebhookSource,
    domain: &str,
    body: &[u8],
    content_type: Option<&str>,
    github_type: Option<&str>,
) -> Result<(String, Map<String, Value>), ()> {
    let protocol = source.protocol().map_err(|_| ())?;
    if protocol == WebhookProtocol::Bearer {
        if source.name_from().is_some() {
            return Err(());
        }
        let name = source.name().filter(|name| webhook_name(name)).ok_or(())?;
        let data: Map<String, Value> = serde_json::from_slice(body).map_err(|_| ())?;
        return Ok((format!("{domain}.{name}"), data));
    }
    if protocol != WebhookProtocol::Github
        && (source.name().is_some() || source.name_from().is_some())
    {
        let data: Map<String, Value> = serde_json::from_slice(body).map_err(|_| ())?;
        let name = if let Some(name) = source.name() {
            name.to_owned()
        } else {
            let raw = source
                .name_from()
                .and_then(|field| data.get(field))
                .and_then(Value::as_str)
                .ok_or(())?;
            raw.chars()
                .map(|ch| match ch {
                    'A'..='Z' => ch.to_ascii_lowercase(),
                    'a'..='z' | '0'..='9' | '_' | '.' => ch,
                    _ => '_',
                })
                .collect()
        };
        if !webhook_name(&name) {
            return Err(());
        }
        return Ok((format!("{domain}.{name}"), data));
    }
    match protocol {
        WebhookProtocol::Native | WebhookProtocol::HmacSha256 => {
            let native: Native = serde_json::from_slice(body).map_err(|_| ())?;
            if !webhook_name(&native.name) {
                return Err(());
            }
            Ok((format!("{domain}.{}", native.name), native.payload))
        }
        WebhookProtocol::Github => {
            let media = content_type
                .unwrap_or("application/json")
                .split(';')
                .next()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            let data = if media == "application/x-www-form-urlencoded" {
                strict_form(body)?
            } else {
                serde_json::from_slice::<Map<String, Value>>(body).map_err(|_| ())?
            };
            let name = github_type.unwrap_or_default().to_ascii_lowercase();
            let name = if webhook_domain(&name) {
                name.as_str()
            } else {
                "unknown"
            };
            Ok((format!("{domain}.{name}"), data))
        }
        WebhookProtocol::Bearer => Err(()),
    }
}

fn strict_form(body: &[u8]) -> Result<Map<String, Value>, ()> {
    let text = std::str::from_utf8(body).map_err(|_| ())?;
    // The URL parser deliberately tolerates malformed escapes/UTF-8. Intake does not.
    let mut decoded = Vec::new();
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let pair = [bytes.next().ok_or(())?, bytes.next().ok_or(())?];
            let value = hex::decode(pair).map_err(|_| ())?;
            decoded.extend(value);
        } else {
            decoded.push(byte);
        }
    }
    std::str::from_utf8(&decoded).map_err(|_| ())?;
    let fields: Vec<_> = form_urlencoded::parse(body).collect();
    if fields.len() != 1 || fields[0].0 != "payload" || text.split('&').count() != 1 {
        return Err(());
    }
    serde_json::from_str(&fields[0].1).map_err(|_| ())
}

/// Maximum request body size accepted by generic signed webhook endpoints before
/// HMAC verification (`single-ingress-webhook-termination`).
pub const MAX_SIGNED_WEBHOOK_BODY_BYTES: usize = 5 * 1024 * 1024;

pub(super) fn read_bounded_body(
    declared_length: Option<usize>,
    reader: &mut dyn std::io::Read,
    max_bytes: usize,
) -> Result<Vec<u8>, (u16, String)> {
    use std::io::Read as _;
    if declared_length.is_some_and(|len| len > max_bytes) {
        return Err((413, "payload too large\n".into()));
    }
    let mut bytes = Vec::new();
    let limit = (max_bytes as u64).saturating_add(1);
    if reader.take(limit).read_to_end(&mut bytes).is_err() {
        return Err((400, "invalid body\n".into()));
    }
    if bytes.len() > max_bytes {
        return Err((413, "payload too large\n".into()));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::{
        SigningSecrets, WebhookProtocol, WebhookSource, decode, strict_form, verify, verify_bearer,
    };

    #[test]
    fn native_wrapper_rejects_unknown_fields() -> Result<(), serde_yaml_ng::Error> {
        let source: WebhookSource = serde_yaml_ng::from_str("{secret: '${HOOK_KEY}'}")?;
        assert!(
            decode(
                &source,
                "erp",
                br#"{"name":"paid","payload":{},"extra":true}"#,
                None,
                None
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn native_wrapper_cannot_select_another_domain() -> Result<(), serde_yaml_ng::Error> {
        let source: WebhookSource = serde_yaml_ng::from_str("{secret: '${HOOK_KEY}'}")?;
        assert!(
            decode(
                &source,
                "erp",
                br#"{"domain":"other","name":"paid","payload":{}}"#,
                None,
                None
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn github_form_requires_the_payload_field() {
        assert!(strict_form(b"x=y").is_err());
    }

    #[test]
    fn github_form_requires_an_object_payload() {
        assert!(strict_form(b"payload=%5B%5D").is_err());
    }

    #[test]
    fn github_form_rejects_fields_alongside_the_payload() {
        assert!(strict_form(b"payload=%7B%7D&note=x").is_err());
    }

    #[test]
    fn github_form_rejects_empty_trailing_fields() {
        assert!(strict_form(b"payload=%7B%7D&").is_err());
    }

    #[test]
    fn unrelated_digest_is_refused_during_key_rotation() {
        let keys = SigningSecrets {
            current: "current-test-key".into(),
            previous: Some("previous-test-key".into()),
        };
        let unrelated_digest = hex::encode([0; 32]);
        assert!(!verify(
            b"{}",
            Some(&unrelated_digest),
            &keys,
            WebhookProtocol::HmacSha256
        ));
    }

    #[test]
    fn generic_verification_requires_a_decodable_digest() {
        let keys = SigningSecrets {
            current: "current-test-key".into(),
            previous: None,
        };
        assert!(!verify(b"{}", None, &keys, WebhookProtocol::HmacSha256));
        assert!(!verify(
            b"{}",
            Some("invalid"),
            &keys,
            WebhookProtocol::HmacSha256
        ));
    }

    #[test]
    fn a_fixed_name_does_not_admit_a_nonobject_body() -> Result<(), serde_yaml_ng::Error> {
        let source: WebhookSource =
            serde_yaml_ng::from_str("{secret: '${HOOK_KEY}', name: issue_alert}")?;
        assert!(decode(&source, "erp", b"[]", None, None).is_err());
        Ok(())
    }

    #[test]
    fn an_unrecognized_event_type_is_not_inferred_from_the_document()
    -> Result<(), Box<dyn std::error::Error>> {
        let source: WebhookSource =
            serde_yaml_ng::from_str("{verify: github, secret: '${HOOK_KEY}'}")?;
        let (name, data) = decode(
            &source,
            "github",
            br#"{"ref":"refs/heads/main"}"#,
            None,
            Some("push invalid"),
        )
        .map_err(|()| "GitHub document was rejected")?;
        insta::assert_json_snapshot!((name, data), @r#"
        [
          "github.unknown",
          {
            "ref": "refs/heads/main"
          }
        ]
        "#);
        Ok(())
    }

    #[test]
    fn read_bounded_body_rejects_declared_and_streamed_oversize_payloads() {
        let mut exact = std::io::Cursor::new(vec![b'a'; 8]);
        assert_eq!(
            super::read_bounded_body(Some(8), &mut exact, 8)
                .unwrap()
                .len(),
            8
        );

        let mut declared_over = std::io::Cursor::new(vec![b'a'; 4]);
        assert_eq!(
            super::read_bounded_body(Some(9), &mut declared_over, 8),
            Err((413, "payload too large\n".into()))
        );

        let mut streamed_over = std::io::Cursor::new(vec![b'a'; 9]);
        assert_eq!(
            super::read_bounded_body(None, &mut streamed_over, 8),
            Err((413, "payload too large\n".into()))
        );
    }

    #[test]
    fn verify_bearer_accepts_case_insensitive_scheme_and_rotation_secrets() {
        let keys = SigningSecrets {
            current: "current-bearer-token".into(),
            previous: Some("previous-bearer-token".into()),
        };
        assert!(verify_bearer(Some("Bearer current-bearer-token"), &keys));
        assert!(verify_bearer(Some("bearer current-bearer-token"), &keys));
        assert!(verify_bearer(Some("BEARER previous-bearer-token"), &keys));
    }

    #[test]
    fn verify_bearer_rejects_missing_wrong_scheme_extra_space_and_empty_tokens() {
        let keys = SigningSecrets {
            current: "current-bearer-token".into(),
            previous: None,
        };
        for header in [
            None,
            Some(""),
            Some("Bearer"),
            Some("Bearer "),
            Some("Bearer  current-bearer-token"),
            Some("Bearer current-bearer-token "),
            Some("Basic current-bearer-token"),
            Some("current-bearer-token"),
            Some("Bearer wrong-token"),
        ] {
            assert!(
                !verify_bearer(header, &keys),
                "expected reject for {header:?}"
            );
        }
    }

    #[test]
    fn signed_verify_fails_closed_for_bearer_protocol() {
        let keys = SigningSecrets {
            current: "current-bearer-token".into(),
            previous: None,
        };
        let digest = hex::encode([0; 32]);
        assert!(!verify(
            b"{}",
            Some(&format!("sha256={digest}")),
            &keys,
            WebhookProtocol::Bearer
        ));
        assert!(!verify(
            b"{}",
            Some("Bearer current-bearer-token"),
            &keys,
            WebhookProtocol::Bearer
        ));
    }

    #[test]
    fn bearer_decode_enforces_fixed_name_and_preserves_payload_as_opaque_data()
    -> Result<(), Box<dyn std::error::Error>> {
        let source: WebhookSource = serde_yaml_ng::from_str(
            "{verify: bearer, secret: '${STUDIO_TOKEN}', name: document_saved}",
        )?;
        let (event_type, data) = decode(
            &source,
            "studio",
            br#"{"name":"other.event","domain":"other","file_id":"abc"}"#,
            Some("text/plain"),
            None,
        )
        .map_err(|()| "bearer document was rejected")?;
        assert_eq!(event_type, "studio.document_saved");
        assert_eq!(
            serde_json::Value::Object(data),
            serde_json::json!({"name":"other.event","domain":"other","file_id":"abc"})
        );
        Ok(())
    }

    #[test]
    fn bearer_decode_fails_closed_without_fixed_name_or_with_nonobject_body()
    -> Result<(), serde_yaml_ng::Error> {
        let missing_name: WebhookSource =
            serde_yaml_ng::from_str("{verify: bearer, secret: '${STUDIO_TOKEN}'}")?;
        assert!(
            decode(
                &missing_name,
                "studio",
                br#"{"name":"paid","payload":{}}"#,
                None,
                None
            )
            .is_err()
        );
        let valid: WebhookSource = serde_yaml_ng::from_str(
            "{verify: bearer, secret: '${STUDIO_TOKEN}', name: document_saved}",
        )?;
        assert!(decode(&valid, "studio", b"[]", None, None).is_err());
        assert!(decode(&valid, "studio", b"{", None, None).is_err());
        Ok(())
    }
}
