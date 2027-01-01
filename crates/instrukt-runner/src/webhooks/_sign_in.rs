//! The sign-in return at `/hooks/inbound/sign-in/<return_id>`
//! (`project/instrukt/spec/feature/runner/mcp-access`): the page the browser is
//! shown, what is taken from it, and the entry kept for the waiting sign-in.

use http::Method;
use instrukt_core::config::Configuration;
use instrukt_core::home::Home;
use sha2::{Digest, Sha256};

use super::_http::{BODY_DEADLINE, BodyRefusal, Reply, Request};
use super::{BODY_TIMED_OUT, blocking};

pub(crate) const SIGN_IN_RETURN_PREFIX: &str = "/hooks/inbound/sign-in/";
pub(crate) const SIGN_IN_METHOD_NOT_ALLOWED_BODY: &str = "GET or POST required\n";
pub(crate) const SIGN_IN_CACHE_CONTROL: &str = "no-store";
pub(crate) const SIGN_IN_REFERRER_POLICY: &str = "no-referrer";
pub(crate) const SIGN_IN_X_CONTENT_TYPE_OPTIONS: &str = "nosniff";
const SIGN_IN_RELAY_SCRIPT: &str = r#"(function(){var h=location.hash.slice(1);if(!h)return;history.replaceState(null,"",location.pathname);var s=document.getElementById("status");if(s)s.textContent="Completing sign-in return...";fetch(location.pathname,{method:"POST",credentials:"omit",referrerPolicy:"same-origin",headers:{"Content-Type":"application/x-www-form-urlencoded"},body:h}).then(function(r){if(s)s.textContent=r.ok?"Sign-in return received. You can return to your conversation.":"Sign-in return was rejected. Return to your conversation and try again.";}).catch(function(){if(s)s.textContent="Sign-in return could not be delivered. Return to your conversation and try again.";});})();"#;
const SIGN_IN_CSP: &str = "default-src 'none'; script-src 'sha256-0Hba8IHmZUrGXT8Ko+fyA1tpLjwG7c3thNJXUJZ+ndE='; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

fn sign_in_page() -> Reply {
    Reply {
        status: 200,
        body: format!(
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Sign-in return received</title></head><body><p id=\"status\">Sign-in return received. You can return to your conversation.</p><script>{SIGN_IN_RELAY_SCRIPT}</script></body></html>\n"
        ),
        headers: vec![
            ("Content-Type", "text/html; charset=utf-8"),
            ("Cache-Control", SIGN_IN_CACHE_CONTROL),
            ("Referrer-Policy", SIGN_IN_REFERRER_POLICY),
            ("X-Content-Type-Options", SIGN_IN_X_CONTENT_TYPE_OPTIONS),
            ("Content-Security-Policy", SIGN_IN_CSP),
        ],
    }
}

const MAX_SIGN_IN_URL_BYTES: usize = 8 * 1024;
const MAX_SIGN_IN_BODY_BYTES: usize = 16 * 1024;

fn is_hex_128(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Answers one request on the sign-in return path.
pub(super) async fn receive(home: &Home, request: &mut Request) -> Reply {
    let mut reply = receive_return(home, request)
        .await
        .unwrap_or_else(|failed| failed);
    // Every reply on the sign-in return path carries no-store, no-referrer,
    // and nosniff, including 4xx/5xx error replies, because the request URL
    // or form body may carry `code`, `state`, or `id_token`.
    for (name, value) in [
        ("Cache-Control", SIGN_IN_CACHE_CONTROL),
        ("Referrer-Policy", SIGN_IN_REFERRER_POLICY),
        ("X-Content-Type-Options", SIGN_IN_X_CONTENT_TYPE_OPTIONS),
    ] {
        if !reply
            .headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case(name))
        {
            reply.headers.push((name, value));
        }
    }
    reply
}

#[derive(Debug, PartialEq, Eq)]
struct ParsedSignInParams {
    state: String,
    code: Option<String>,
    error: Option<String>,
    iss: Option<String>,
    id_token: Option<String>,
}

fn parse_sign_in_params(raw: &str) -> Result<Option<ParsedSignInParams>, &'static str> {
    if !valid_percent_encoding(raw) {
        return Err("malformed query encoding\n");
    }

    let mut state: Option<String> = None;
    let mut code: Option<String> = None;
    let mut error: Option<String> = None;
    let mut iss: Option<String> = None;
    let mut id_token: Option<String> = None;
    for (k, v) in form_urlencoded::parse(raw.as_bytes()) {
        match k.as_ref() {
            "state" => {
                if state.is_some() || v.is_empty() {
                    return Err("invalid sign-in return parameters\n");
                }
                state = Some(v.into_owned());
            }
            "code" => {
                if code.is_some() || v.is_empty() {
                    return Err("invalid sign-in return parameters\n");
                }
                code = Some(v.into_owned());
            }
            "error" => {
                if error.is_some() || v.is_empty() {
                    return Err("invalid sign-in return parameters\n");
                }
                error = Some(v.into_owned());
            }
            "iss" => {
                if iss.is_some() || v.is_empty() {
                    return Err("invalid sign-in return parameters\n");
                }
                iss = Some(v.into_owned());
            }
            "id_token" => {
                if id_token.is_some() || v.is_empty() {
                    return Err("invalid sign-in return parameters\n");
                }
                id_token = Some(v.into_owned());
            }
            _ => {}
        }
    }

    let Some(state) = state else {
        return Ok(None);
    };
    if code.is_some() == error.is_some() {
        return Err("sign-in return requires exactly one of code or error\n");
    }
    if id_token.is_some() && code.is_none() {
        return Err("id_token requires code\n");
    }
    Ok(Some(ParsedSignInParams {
        state,
        code,
        error,
        iss,
        id_token,
    }))
}

pub(super) fn ingress_origin(ingress_url: Option<&str>) -> Option<String> {
    let parsed = url::Url::parse(ingress_url?).ok()?;
    let origin = parsed.origin();
    origin.is_tuple().then(|| origin.ascii_serialization())
}

fn is_form_urlencoded_content_type(value: &str) -> bool {
    value
        .split(';')
        .next()
        .map(str::trim)
        .is_some_and(|media| media.eq_ignore_ascii_case("application/x-www-form-urlencoded"))
}

/// Why a form is not taken as a sign-in return, whatever it carries.
#[derive(Debug, PartialEq, Eq)]
enum FormRefusal {
    Origin,
    MediaType,
    TooLarge,
}

impl FormRefusal {
    fn reply(self) -> Reply {
        match self {
            Self::Origin => refused_return(403, "origin", "forbidden sign-in return origin\n"),
            Self::MediaType => {
                refused_return(403, "media_type", "unsupported sign-in return media type\n")
            }
            Self::TooLarge => refused_return(400, "body_too_large", "request too large\n"),
        }
    }
}

/// Answers a refused form. The log record names the refusal alone: nothing of
/// the request, which may carry `code`, `state` or `id_token`, is at hand here.
fn refused_return(status: u16, reason: &'static str, message: &'static str) -> Reply {
    tracing::warn!(
        event = "sign_in_return_post_refused",
        status,
        reason,
        "sign-in return POST refused"
    );
    Reply::plain(status, message)
}

/// Admits a form only from the return page this ingress itself serves, as a
/// browser names its `origin`, and only within what a return may take.
/// Without an ingress URL no page is that one, so no form is admitted.
fn admit_return_form(
    ingress_url: Option<&str>,
    origin: Option<&str>,
    content_type: Option<&str>,
    length: Option<usize>,
) -> Result<(), FormRefusal> {
    let own = ingress_origin(ingress_url).ok_or(FormRefusal::Origin)?;
    if origin != Some(own.as_str()) {
        return Err(FormRefusal::Origin);
    }
    if !content_type.is_some_and(is_form_urlencoded_content_type) {
        return Err(FormRefusal::MediaType);
    }
    if length.is_some_and(|length| length > MAX_SIGN_IN_BODY_BYTES) {
        return Err(FormRefusal::TooLarge);
    }
    Ok(())
}

/// Handle `GET /hooks/inbound/sign-in/<return_id>?...` and same-origin form
/// `POST /hooks/inbound/sign-in/<return_id>` (fragment relay).
/// Never logs query, form, state, code, or `id_token`.
async fn receive_return(home: &Home, request: &mut Request) -> Result<Reply, Reply> {
    let response_mode = match *request.method() {
        Method::GET => crate::mcp::SignInResponseMode::Query,
        Method::POST => crate::mcp::SignInResponseMode::Fragment,
        _ => return Ok(Reply::plain(405, SIGN_IN_METHOD_NOT_ALLOWED_BODY)),
    };
    let raw_url = request.url().to_owned();
    if raw_url.len() > MAX_SIGN_IN_URL_BYTES {
        return Ok(Reply::plain(400, "request too large\n"));
    }
    let (path, query) = match raw_url.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (raw_url.as_str(), None),
    };
    let Some(return_id) = path.strip_prefix(SIGN_IN_RETURN_PREFIX) else {
        return Ok(Reply::plain(404, "endpoint absent\n"));
    };
    if !is_hex_128(return_id) {
        return Ok(Reply::plain(404, "endpoint absent\n"));
    }

    let raw_params = match response_mode {
        crate::mcp::SignInResponseMode::Query => {
            let Some(query) = query else {
                // Return without `state` is discarded cleanly, showing the same plain page.
                return Ok(sign_in_page());
            };
            query.to_owned()
        }
        crate::mcp::SignInResponseMode::Fragment => read_return_form(home, request).await?,
    };

    let params = match parse_sign_in_params(&raw_params) {
        Ok(Some(params)) => params,
        Ok(None) => return Ok(sign_in_page()),
        Err(message) => {
            if response_mode == crate::mcp::SignInResponseMode::Fragment {
                return Ok(refused_return(400, "malformed_form", message));
            }
            return Ok(Reply::plain(400, message));
        }
    };

    let state_digest = hex::encode(Sha256::digest(params.state.as_bytes()));
    let entry = crate::mcp::SignInReturnEntry {
        return_id: return_id.to_owned(),
        response_mode,
        code: params.code,
        error: params.error,
        iss: params.iss,
        id_token: params.id_token,
    };
    let home = home.clone();
    blocking(move || keep_return(&home, &state_digest, &entry)).await
}

fn unreadable_ingress() -> Reply {
    Reply::plain(500, "cannot read ingress configuration\n")
}

/// The form of a return that the page of this ingress sent.
async fn read_return_form(home: &Home, request: &mut Request) -> Result<String, Reply> {
    let inspection = home.clone();
    let ingress = blocking(move || {
        Configuration::load_global(&inspection).and_then(|config| config.ingress())
    })
    .await?
    .map_err(|_| unreadable_ingress())?;
    admit_return_form(
        ingress.url.as_deref(),
        request.header("Origin").as_deref(),
        request.header("Content-Type").as_deref(),
        request.body_length(),
    )
    .map_err(FormRefusal::reply)?;
    let form = request
        .read_body(MAX_SIGN_IN_BODY_BYTES, BODY_DEADLINE)
        .await
        .map_err(|refusal| match refusal {
            BodyRefusal::TooLarge => FormRefusal::TooLarge.reply(),
            BodyRefusal::Unreadable => refused_return(400, "unreadable_body", "invalid body\n"),
            BodyRefusal::TimedOut => refused_return(408, "body_timed_out", BODY_TIMED_OUT),
        })?;
    String::from_utf8(form.into())
        .map_err(|_| refused_return(400, "invalid_utf8", "malformed form encoding\n"))
}

/// Keeps `entry` for the sign-in that waits for it. The store takes the first
/// one for a state, so returns that arrive together need no order here.
fn keep_return(home: &Home, state_digest: &str, entry: &crate::mcp::SignInReturnEntry) -> Reply {
    let Ok(global) = Configuration::load_global(home) else {
        return unreadable_ingress();
    };
    let stored =
        crate::mcp::SignInStore::open(&global).and_then(|store| store.store(state_digest, entry));
    match stored {
        Ok(crate::mcp::StoreOutcome::Stored | crate::mcp::StoreOutcome::Duplicate) => {
            sign_in_page()
        }
        Ok(crate::mcp::StoreOutcome::Full) => {
            Reply::plain(503, "sign-in capacity reached; retry shortly\n")
        }
        Err(_) => Reply::plain(502, "cluster store unavailable\n"),
    }
}

fn valid_percent_encoding(query: &str) -> bool {
    let bytes = query.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len()
                || !bytes[i + 1].is_ascii_hexdigit()
                || !bytes[i + 2].is_ascii_hexdigit()
            {
                return false;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;
    use sha2::{Digest, Sha256};

    use super::{
        FormRefusal, MAX_SIGN_IN_BODY_BYTES, ParsedSignInParams, SIGN_IN_CSP, SIGN_IN_RELAY_SCRIPT,
        admit_return_form, ingress_origin, is_form_urlencoded_content_type, parse_sign_in_params,
        sign_in_page,
    };

    #[test]
    fn sign_in_page_csp_matches_inline_relay_script_sha256() {
        let digest = Sha256::digest(SIGN_IN_RELAY_SCRIPT.as_bytes());
        let expected_token = format!(
            "'sha256-{}'",
            base64::engine::general_purpose::STANDARD.encode(digest)
        );
        let reply = sign_in_page();
        assert_eq!(reply.status, 200);
        assert!(
            reply
                .body
                .contains(&format!("<script>{SIGN_IN_RELAY_SCRIPT}</script>"))
        );
        assert!(
            SIGN_IN_CSP.contains(&expected_token),
            "SIGN_IN_CSP {SIGN_IN_CSP:?} must authorize {expected_token}"
        );
        assert!(
            reply
                .headers
                .iter()
                .any(|(k, v)| *k == "Content-Security-Policy" && *v == SIGN_IN_CSP)
        );
        assert!(
            reply
                .headers
                .iter()
                .any(|(k, v)| *k == "X-Content-Type-Options" && *v == "nosniff")
        );
    }

    #[test]
    fn parse_sign_in_params_accepts_code_with_id_token_and_ignores_unknown_fields() {
        let parsed = parse_sign_in_params(
            "state=st1&code=cd1&id_token=eyJ.eyJ.sig&iss=https%3A%2F%2Fid.example&session_state=ignored",
        )
        .expect("valid params");
        assert_eq!(
            parsed,
            Some(ParsedSignInParams {
                state: "st1".to_owned(),
                code: Some("cd1".to_owned()),
                error: None,
                iss: Some("https://id.example".to_owned()),
                id_token: Some("eyJ.eyJ.sig".to_owned()),
            })
        );
    }

    #[test]
    fn parse_sign_in_params_returns_none_when_state_is_absent() {
        assert_eq!(parse_sign_in_params("code=cd1").expect("no state"), None);
        assert_eq!(parse_sign_in_params("").expect("empty"), None);
    }

    #[test]
    fn parse_sign_in_params_rejects_id_token_with_error_only() {
        assert!(
            parse_sign_in_params("state=st1&error=access_denied&id_token=eyJ.eyJ.sig").is_err()
        );
    }

    #[test]
    fn parse_sign_in_params_rejects_both_code_and_error() {
        assert!(parse_sign_in_params("state=st1&code=cd1&error=access_denied").is_err());
    }

    #[test]
    fn parse_sign_in_params_rejects_missing_code_and_error() {
        assert!(parse_sign_in_params("state=st1").is_err());
    }

    #[test]
    fn parse_sign_in_params_rejects_repeated_id_token() {
        assert!(parse_sign_in_params("state=st1&code=cd1&id_token=a&id_token=b").is_err());
    }

    #[test]
    fn parse_sign_in_params_rejects_malformed_percent_encoding() {
        assert!(parse_sign_in_params("state=st1&code=cd%ZZ").is_err());
    }

    #[test]
    fn ingress_origin_extracts_scheme_host_port_and_drops_path() {
        assert_eq!(
            ingress_origin(Some("https://ingress.example:8443/prefix?a=b")),
            Some("https://ingress.example:8443".to_owned())
        );
    }

    #[test]
    fn ingress_origin_returns_none_for_invalid_url() {
        assert_eq!(ingress_origin(Some("not-a-url")), None);
    }

    #[test]
    fn form_urlencoded_content_type_accepts_case_insensitive_with_charset() {
        assert!(is_form_urlencoded_content_type(
            "Application/X-WWW-Form-Urlencoded; charset=utf-8"
        ));
    }

    const INGRESS: Option<&str> = Some("https://ingress.example/base");
    const FORM: Option<&str> = Some("application/x-www-form-urlencoded");

    /// What becomes of a short form a page of `origin` sends to [`INGRESS`].
    fn sent_from(origin: Option<&str>) -> Result<(), FormRefusal> {
        admit_return_form(INGRESS, origin, FORM, Some(20))
    }

    #[test]
    fn a_return_form_of_the_ingress_page_is_admitted() {
        assert_eq!(sent_from(Some("https://ingress.example")), Ok(()));
    }

    #[test]
    fn a_return_form_of_another_site_is_refused() {
        assert_eq!(
            sent_from(Some("https://evil.example")),
            Err(FormRefusal::Origin)
        );
    }

    #[test]
    fn a_return_form_of_a_page_that_hides_its_origin_is_refused() {
        assert_eq!(sent_from(Some("null")), Err(FormRefusal::Origin));
    }

    #[test]
    fn a_return_form_that_names_no_origin_is_refused() {
        assert_eq!(sent_from(None), Err(FormRefusal::Origin));
    }

    #[test]
    fn without_an_ingress_url_a_form_that_names_no_origin_is_refused() {
        assert_eq!(
            admit_return_form(None, None, FORM, Some(20)),
            Err(FormRefusal::Origin)
        );
    }

    #[test]
    fn a_return_sent_as_json_is_refused() {
        assert_eq!(
            admit_return_form(
                INGRESS,
                Some("https://ingress.example"),
                Some("application/json"),
                Some(20)
            ),
            Err(FormRefusal::MediaType)
        );
    }

    #[test]
    fn a_return_form_that_declares_more_than_the_limit_is_refused() {
        assert_eq!(
            admit_return_form(
                INGRESS,
                Some("https://ingress.example"),
                FORM,
                Some(MAX_SIGN_IN_BODY_BYTES + 1)
            ),
            Err(FormRefusal::TooLarge)
        );
    }
}
