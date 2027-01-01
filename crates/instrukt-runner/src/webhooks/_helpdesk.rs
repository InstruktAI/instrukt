//! Public channel-neutral email-verification landing route served at
//! `/hooks/inbound/helpdesk/verify/<token>` (`project/instrukt/spec/feature/company/visitor-assistance`,
//! `UC-VA2`).

use std::time::Duration;

use instrukt_core::config::Configuration;
use instrukt_core::home::Home;
use jiff::Timestamp;

use super::_sign_in::{
    SIGN_IN_CACHE_CONTROL, SIGN_IN_REFERRER_POLICY, SIGN_IN_X_CONTENT_TYPE_OPTIONS, ingress_origin,
};

pub const HELPDESK_VERIFY_PREFIX: &str = "/hooks/inbound/helpdesk/verify/";
const HELPDESK_VERIFY_CONFIRM_CSP: &str =
    "default-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";
const HELPDESK_VERIFY_CSP: &str =
    "default-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// Public channel-neutral email-verification landing handler served at
/// `/hooks/inbound/helpdesk/verify/<token>` (`project/instrukt/spec/feature/company/visitor-assistance`,
/// `UC-VA2`).
///
/// Security invariants:
/// - Rejects `HEAD` and methods other than `GET` / `POST` with `405` without mutating state.
/// - `GET` is strictly non-mutating: it validates token syntax and renders a static HTML
///   confirmation form (`<form method="POST">`) with `Referrer-Policy: same-origin` (so real
///   browsers send the real tuple `Origin` on same-origin form submission under the WHATWG Fetch
///   Standard while still sending zero `Referer` cross-origin), without touching
///   `state/helpdesk.db`, consuming tokens, or starting AI turns — defeating automated
///   mail-security link scanners (Microsoft Safe Links, Proofpoint, Mimecast).
/// - `POST` alone consumes the single-use token, rejecting cross-site fetches (`Sec-Fetch-Site:
///   cross-site`) and `Origin: null` or mismatched `Origin` headers against configured
///   `ingress.url` when present, and sets `Referrer-Policy: no-referrer` on all terminal/error
///   responses.
/// - Sets `Cache-Control: no-store`, `X-Content-Type-Options: nosniff`, and strict CSP on every
///   response.
/// - Never logs raw verification tokens, URLs, or visitor email addresses.
/// - Renders static non-redirecting HTML without echoing tokens or visitor email addresses.
pub fn handle_helpdesk_verify_request(
    home: &Home,
    method: &str,
    url: &str,
    now: Timestamp,
) -> (u16, Vec<(&'static str, &'static str)>, String) {
    handle_helpdesk_verify_http(home, method, url, None, None, now)
}

/// HTTP-header-aware entry point called by the loopback ingress receiver so
/// `POST` verification requests validate `Origin` and `Sec-Fetch-Site`.
pub fn handle_helpdesk_verify_http(
    home: &Home,
    method: &str,
    url: &str,
    origin: Option<&str>,
    sec_fetch_site: Option<&str>,
    now: Timestamp,
) -> (u16, Vec<(&'static str, &'static str)>, String) {
    let html_headers_with = |referrer_policy: &'static str, csp: &'static str| {
        vec![
            ("Content-Type", "text/html; charset=utf-8"),
            ("Cache-Control", SIGN_IN_CACHE_CONTROL),
            ("Referrer-Policy", referrer_policy),
            ("X-Content-Type-Options", SIGN_IN_X_CONTENT_TYPE_OPTIONS),
            ("Content-Security-Policy", csp),
        ]
    };
    let html_headers = || html_headers_with(SIGN_IN_REFERRER_POLICY, HELPDESK_VERIFY_CSP);
    let page = |title: &str, body_html: &str| {
        format!(
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>{title}</title></head><body><h1>{title}</h1>{body_html}</body></html>\n"
        )
    };
    let text_page = |title: &str, message: &str| page(title, &format!("<p>{message}</p>"));

    if !matches!(method, "GET" | "POST") {
        let mut headers = html_headers();
        headers.push(("Allow", "GET, POST"));
        return (
            405,
            headers,
            text_page(
                "Method not allowed",
                "Open the verification link from your email in a browser to continue.",
            ),
        );
    }

    let path_only = url.split('?').next().unwrap_or("");
    let raw_token = path_only.strip_prefix(HELPDESK_VERIFY_PREFIX).unwrap_or("");
    if raw_token.contains('/') || !crate::jailed::is_valid_verification_token_syntax(raw_token) {
        return (
            400,
            html_headers(),
            text_page(
                "Verification link invalid",
                "This verification link is invalid or has expired. Return to your conversation and send your email address again to receive a fresh link.",
            ),
        );
    }

    // `GET` NEVER consumes the token or mutates state so automated mail-security
    // link scanners fetching the URL cannot complete verification on a stranger's behalf.
    // `Referrer-Policy: same-origin` is required under the WHATWG Fetch Standard so a plain
    // HTML `<form method="POST">` sends the real tuple `Origin` header (rather than `Origin: null`)
    // on same-origin submission while still sending no `Referer` to any cross-origin destination.
    if method == "GET" {
        return (
            200,
            html_headers_with("same-origin", HELPDESK_VERIFY_CONFIRM_CSP),
            page(
                "Confirm email verification",
                "<p>Click below to verify your email address and continue your conversation.</p><form method=\"POST\"><button type=\"submit\">Confirm email verification</button></form>",
            ),
        );
    }

    // `POST`: reject cross-site submissions when fetch metadata or Origin headers indicate one.
    if sec_fetch_site.is_some_and(|v| v.trim().eq_ignore_ascii_case("cross-site")) {
        return (
            403,
            html_headers(),
            text_page(
                "Verification request refused",
                "Open the verification link directly from your email and click the confirmation button.",
            ),
        );
    }
    if let Some(req_origin) = origin.map(str::trim).filter(|v| !v.is_empty()) {
        let expected_origin = Configuration::load_global(home).ok().and_then(|cfg| {
            let url = cfg.ingress().ok().and_then(|ing| ing.url).or_else(|| {
                cfg.get_str("ingress.url", &instrukt_core::config::Env::default())
                    .ok()
            });
            ingress_origin(url.as_deref())
        });
        let mismatch = req_origin.eq_ignore_ascii_case("null")
            || expected_origin
                .as_deref()
                .is_some_and(|expected| req_origin != expected);
        if mismatch {
            return (
                403,
                html_headers(),
                text_page(
                    "Verification request refused",
                    "Open the verification link directly from your email and click the confirmation button.",
                ),
            );
        }
    }

    match crate::jailed::consume_verification_token(home, raw_token, now) {
        Ok(crate::jailed::VerificationOutcome::Verified(link)) => {
            crate::jailed::emit_verification_completed(
                home,
                link.company.as_str(),
                &link.connector,
                &link.conversation,
                &link.channel_ref,
                now,
            );
            publish_verification_trigger_best_effort(home, &link, now);
            (
                200,
                html_headers(),
                text_page(
                    "Email verified",
                    "Your email address is verified. You can return to your conversation now — we are getting started on your request there.",
                ),
            )
        }
        Ok(crate::jailed::VerificationOutcome::AlreadyUsed) => (
            410,
            html_headers(),
            text_page(
                "Verification link already used",
                "This verification link has already been used. Return to your conversation to continue, or send your email address again if you need a new link.",
            ),
        ),
        Ok(crate::jailed::VerificationOutcome::InvalidOrExpired) => (
            400,
            html_headers(),
            text_page(
                "Verification link expired or invalid",
                "This verification link is invalid or has expired. Return to your conversation and send your email address again to receive a fresh link.",
            ),
        ),
        Err(error) => {
            tracing::warn!(
                event = "helpdesk_verification_store_error",
                error = %error,
                "helpdesk email verification failed due to store error"
            );
            (
                503,
                html_headers(),
                text_page(
                    "Temporarily unavailable",
                    "Verification is temporarily unavailable. Please try opening the link again shortly.",
                ),
            )
        }
    }
}

/// Best-effort publishes a trusted `verification_completed` trigger onto local
/// `INSTRUKT_CONVERSATIONS` so the company conversation consumer starts the
/// visitor's opening jailed turn automatically.
pub fn publish_verification_trigger_best_effort(
    home: &Home,
    link: &crate::jailed::VerifiedChannelLink,
    now: Timestamp,
) {
    let Ok(global) = Configuration::load_global(home) else {
        return;
    };
    let Ok(Some(nats_decl)) = global.nats_declaration() else {
        return;
    };
    if nats_decl.local_url.is_none() {
        return;
    }
    let Ok(transport) = crate::transport::EventTransport::from_config(&global) else {
        return;
    };
    let Ok(client) = transport.endpoint(crate::transport::EventScope::Local) else {
        return;
    };

    let (provider_conversation, registration, reply_reference) = link
        .reply_context_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
        .map(|v| {
            let conv = v
                .get("provider_conversation")
                .and_then(|s| s.as_str())
                .map(str::to_owned)
                .unwrap_or_else(|| link.conversation.clone());
            let reg = v
                .get("registration")
                .and_then(|s| s.as_str())
                .map(str::to_owned);
            let rref = v
                .get("reply_reference")
                .and_then(|s| s.as_str())
                .map(str::to_owned);
            (conv, reg, rref)
        })
        .unwrap_or_else(|| (link.conversation.clone(), None, None));

    let payload = serde_json::json!({
        "company": link.company.as_str(),
        "incoming": {
            "connector": link.connector,
            "conversation": provider_conversation,
            "message": link.opening_request_id,
            "sender": link.sender_id,
            "written_at": now.to_string(),
            "text": "",
            "is_direct": true,
            "registration": registration,
            "reply_reference": reply_reference,
        },
        "visitor_trigger": {
            "kind": "verification_completed",
            "channel_ref": link.channel_ref,
            "challenge_id": link.challenge_id,
        }
    });
    let Ok(bytes) = serde_json::to_vec(&payload) else {
        return;
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    let msg_id = link.opening_request_id.clone();
    let _ = instrukt_outside::runtime::block_on(async move {
        crate::transport::conversation_relay::publish_local_conversation_within(
            &client, &msg_id, bytes, deadline,
        )
        .await
    });
}
