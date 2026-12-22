//! Stable addressed-input identities and per-piece session authorship markers
//! shared by outbound posting, delivery, context selection, and retained
//! membership.
use instrukt_connector::{OriginMalformed, PostOrigin};
use instrukt_core::ids::SessionRef;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use super::ConversationError;

const POST_ORIGIN_VERSION: u8 = 1;
const POST_ORIGIN_DOMAIN: &str = "instrukt-company-post-origin-v1";
const NONCE_HEX_LEN: usize = 32;
const DIGEST_HEX_LEN: usize = 64;

pub(super) fn addressed_input_id(
    key: &str,
    conversation: &str,
    message: &str,
    boundary: &str,
) -> Result<String, serde_json::Error> {
    Ok(format!(
        "instrukt-company-{}",
        hex::encode(Sha256::digest(serde_json::to_vec(&(
            key,
            conversation,
            message,
            boundary
        ))?))
    ))
}

fn is_lower_hex(text: &str, expected_len: usize) -> bool {
    text.len() == expected_len
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn post_origin_digest(
    nonce: &str,
    company: &str,
    connector: &str,
    session: &SessionRef,
) -> Result<String, serde_json::Error> {
    let payload = serde_json::to_vec(&(
        POST_ORIGIN_DOMAIN,
        POST_ORIGIN_VERSION,
        nonce,
        company,
        connector,
        session.runtime.as_str(),
        session.id.as_str(),
    ))?;
    Ok(hex::encode(Sha256::digest(payload)))
}

/// Mint one fresh per-piece authorship marker scoped to `(company, connector, session)`.
pub(super) fn create_post_origin(
    company: &str,
    connector: &str,
    session: &SessionRef,
) -> Result<PostOrigin, ConversationError> {
    let nonce = instrukt_runner::keyed::request_id()?;
    let digest = post_origin_digest(&nonce, company, connector, session)?;
    let origin = PostOrigin {
        version: POST_ORIGIN_VERSION,
        nonce,
        digest,
        answer_to: None,
    };
    validate_post_origin(&origin).map_err(|reason| {
        ConversationError::Refused(format!("invalid post origin: {}", reason.as_str()))
    })?;
    Ok(origin)
}

/// The session waiting for the answer to a post, when the marker was made for
/// that very session.
pub(super) fn answer_address(
    origin: &PostOrigin,
    company: &str,
    connector: &str,
) -> Option<SessionRef> {
    let session: SessionRef = origin.answer_to.as_deref()?.parse().ok()?;
    matches!(
        matches_post_origin(origin, company, connector, &session),
        Ok(true)
    )
    .then_some(session)
}

/// Validate the structural shape and version of a decoded [`PostOrigin`].
pub(super) fn validate_post_origin(origin: &PostOrigin) -> Result<(), OriginMalformed> {
    if origin.version != POST_ORIGIN_VERSION {
        return Err(OriginMalformed::UnsupportedVersion);
    }
    if !is_lower_hex(&origin.nonce, NONCE_HEX_LEN) {
        return Err(OriginMalformed::InvalidNonce);
    }
    if !is_lower_hex(&origin.digest, DIGEST_HEX_LEN) {
        return Err(OriginMalformed::InvalidDigest);
    }
    Ok(())
}

/// Compare a decoded marker against `(company, connector, session)`.
pub(super) fn matches_post_origin(
    origin: &PostOrigin,
    company: &str,
    connector: &str,
    session: &SessionRef,
) -> Result<bool, OriginMalformed> {
    validate_post_origin(origin)?;
    let Ok(expected) = post_origin_digest(&origin.nonce, company, connector, session) else {
        return Ok(false);
    };
    Ok(bool::from(
        origin.digest.as_bytes().ct_eq(expected.as_bytes()),
    ))
}

#[cfg(test)]
mod tests {
    use instrukt_connector::{OriginMalformed, PostOrigin};
    use instrukt_core::ids::SessionRef;

    use super::{answer_address, create_post_origin, matches_post_origin};

    #[test]
    fn post_origin_matches_only_exact_company_connector_and_session() {
        let session: SessionRef = "t3:session-a".parse().unwrap();
        let other_session: SessionRef = "t3:session-b".parse().unwrap();
        let other_runtime: SessionRef = "codex:session-a".parse().unwrap();

        let first = create_post_origin("acme", "slack", &session).unwrap();
        let second = create_post_origin("acme", "slack", &session).unwrap();
        assert_ne!(first.nonce, second.nonce);
        assert_ne!(first.digest, second.digest);

        assert_eq!(
            matches_post_origin(&first, "acme", "slack", &session),
            Ok(true)
        );
        assert_eq!(
            matches_post_origin(&second, "acme", "slack", &session),
            Ok(true)
        );
        assert_eq!(
            matches_post_origin(&first, "acme", "slack", &other_session),
            Ok(false)
        );
        assert_eq!(
            matches_post_origin(&first, "acme", "slack", &other_runtime),
            Ok(false)
        );
        assert_eq!(
            matches_post_origin(&first, "bravo", "slack", &session),
            Ok(false)
        );
        assert_eq!(
            matches_post_origin(&first, "acme", "second", &session),
            Ok(false)
        );

        insta::assert_snapshot!(format!("{first:?}"), @"PostOrigin { version: 1, .. }");
    }

    #[test]
    fn only_the_writing_session_can_be_named_as_waiting_for_the_answer() {
        let session: SessionRef = "t3:session-a".parse().unwrap();
        let origin = create_post_origin("acme", "slack", &session).unwrap();
        assert_eq!(answer_address(&origin, "acme", "slack"), None);

        let asked = PostOrigin {
            answer_to: Some(session.to_string()),
            ..origin.clone()
        };
        assert_eq!(answer_address(&asked, "acme", "slack"), Some(session));
        assert_eq!(answer_address(&asked, "bravo", "slack"), None);

        for claimed in ["t3:session-b", "not a session"] {
            let forged = PostOrigin {
                answer_to: Some(claimed.into()),
                ..origin.clone()
            };
            assert_eq!(answer_address(&forged, "acme", "slack"), None);
        }
    }

    #[test]
    fn post_origin_rejects_unsupported_version() {
        let session: SessionRef = "t3:session-a".parse().unwrap();
        let valid = create_post_origin("acme", "slack", &session).unwrap();
        assert_eq!(
            matches_post_origin(
                &PostOrigin {
                    version: 9,
                    ..valid
                },
                "acme",
                "slack",
                &session,
            ),
            Err(OriginMalformed::UnsupportedVersion)
        );
    }

    #[test]
    fn post_origin_rejects_malformed_nonce() {
        let session: SessionRef = "t3:session-a".parse().unwrap();
        let valid = create_post_origin("acme", "slack", &session).unwrap();
        assert_eq!(
            matches_post_origin(
                &PostOrigin {
                    nonce: "short".into(),
                    ..valid
                },
                "acme",
                "slack",
                &session,
            ),
            Err(OriginMalformed::InvalidNonce)
        );
    }

    #[test]
    fn post_origin_rejects_malformed_digest() {
        let session: SessionRef = "t3:session-a".parse().unwrap();
        let valid = create_post_origin("acme", "slack", &session).unwrap();
        assert_eq!(
            matches_post_origin(
                &PostOrigin {
                    digest: "not-hex".into(),
                    ..valid
                },
                "acme",
                "slack",
                &session,
            ),
            Err(OriginMalformed::InvalidDigest)
        );
    }
}
