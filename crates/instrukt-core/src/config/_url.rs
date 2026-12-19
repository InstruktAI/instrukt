//! Shared URL admission and credential-redaction policy for configuration
//! (`_mcp`, `_webhooks`, `_conversation_routes`, `_backup`, `_llm`, `_feedback`).

/// Admission policy for an HTTP/HTTPS URL declared in configuration.
#[derive(Debug, Clone, Copy)]
pub(super) struct UrlPolicy {
    /// Trim leading/trailing whitespace before parsing.
    pub trim: bool,
    /// Permit `http://` when the host is loopback (`localhost`, `127.0.0.0/8`, `::1`).
    pub allow_loopback_http: bool,
    /// Permit embedded username/password (`user:pass@`).
    pub allow_userinfo: bool,
    /// Permit a `?query` component.
    pub allow_query: bool,
    /// Permit a `#fragment` component.
    pub allow_fragment: bool,
}

/// `https://` with a host, or loopback `http://` (used by MCP server `url`).
pub(super) const HTTPS_OR_LOOPBACK: UrlPolicy = UrlPolicy {
    trim: false,
    allow_loopback_http: true,
    allow_userinfo: true,
    allow_query: true,
    allow_fragment: true,
};

/// Absolute `https://` without credentials or fragment (used by MCP `sign_in.identity.url`).
pub(super) const HTTPS_IDENTITY: UrlPolicy = UrlPolicy {
    trim: false,
    allow_loopback_http: false,
    allow_userinfo: false,
    allow_query: true,
    allow_fragment: false,
};

/// `https://` or loopback `http://` without credentials, query, or fragment
/// (used by MCP OAuth `issuer`).
pub(super) const HTTPS_OR_LOOPBACK_CLEAN: UrlPolicy = UrlPolicy {
    trim: false,
    allow_loopback_http: true,
    allow_userinfo: false,
    allow_query: false,
    allow_fragment: false,
};

/// Trimmed `https://` or loopback `http://` without credentials, query, or
/// fragment (used by `ingress.url`, `backup.endpoint`, and `llm.*.url`).
pub(super) const INGRESS_ENDPOINT: UrlPolicy = UrlPolicy {
    trim: true,
    allow_loopback_http: true,
    allow_userinfo: false,
    allow_query: false,
    allow_fragment: false,
};

/// Trimmed strict `https://` without credentials, query, or fragment (used by
/// `ingress.url` when `ingress.conversations` is declared).
pub(super) const HTTPS_INGRESS_ENDPOINT: UrlPolicy = UrlPolicy {
    trim: true,
    allow_loopback_http: false,
    allow_userinfo: false,
    allow_query: false,
    allow_fragment: false,
};

fn is_loopback_host(host: Option<url::Host<&str>>) -> bool {
    match host {
        Some(url::Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    }
}

/// Parses `raw` if it satisfies `policy`.
pub(super) fn parse_admitted(raw: &str, policy: UrlPolicy) -> Option<url::Url> {
    let candidate = if policy.trim { raw.trim() } else { raw };
    let parsed = url::Url::parse(candidate).ok()?;
    let scheme_ok = match parsed.scheme() {
        "https" => parsed.host().is_some(),
        "http" => policy.allow_loopback_http && is_loopback_host(parsed.host()),
        _ => false,
    };
    if !scheme_ok {
        return None;
    }
    if !policy.allow_userinfo && (!parsed.username().is_empty() || parsed.password().is_some()) {
        return None;
    }
    if !policy.allow_query && parsed.query().is_some() {
        return None;
    }
    if !policy.allow_fragment && parsed.fragment().is_some() {
        return None;
    }
    Some(parsed)
}

/// Whether `raw` satisfies `policy`.
pub(super) fn is_admitted(raw: &str, policy: UrlPolicy) -> bool {
    parse_admitted(raw, policy).is_some()
}

/// Parses a literal absolute `https://` destination URL (no whitespace,
/// control characters, interpolation braces, userinfo, or fragment; query is
/// allowed), returning a secret-safe refusal reason on failure.
pub(super) fn parse_strict_literal_https(raw: &str) -> Result<url::Url, &'static str> {
    if raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(
            "expected `off`, `upstream`, or a literal absolute HTTPS URL without whitespace or control characters",
        );
    }
    if raw.contains("${") || raw.contains('{') || raw.contains('}') {
        return Err("feedback.destination must be a literal address without interpolation");
    }
    if raw.contains('#') {
        return Err("feedback.destination must not contain a fragment");
    }
    let Some(after_scheme) = raw.strip_prefix("https://") else {
        return Err("expected `off`, `upstream`, or an absolute `https://` URL");
    };
    let authority = after_scheme.split(['/', '?']).next().unwrap_or_default();
    if authority.is_empty() {
        return Err("feedback.destination must include a host");
    }
    if authority.contains('@') {
        return Err("feedback.destination must not embed userinfo or credentials");
    }
    let parsed = url::Url::parse(raw)
        .map_err(|_| "expected `off`, `upstream`, or a valid absolute HTTPS URL")?;
    if parse_admitted(parsed.as_str(), HTTPS_IDENTITY).is_none() {
        return Err("expected an absolute HTTPS URL with a host and no userinfo or fragment");
    }
    Ok(parsed)
}

/// Redacts embedded credentials (and optionally query/fragment) from a URL
/// before display or interpolation. Returns `None` when nothing sensitive is
/// present; falls back to `placeholder` when an unparseable or non-mutable URL
/// contains sensitive delimiters.
pub(super) fn redact_url(
    raw: &str,
    strip_query_and_fragment: bool,
    placeholder: &str,
) -> Option<String> {
    let candidate = if strip_query_and_fragment {
        raw.trim()
    } else {
        raw
    };
    match url::Url::parse(candidate) {
        Ok(mut parsed) => {
            let has_userinfo = !parsed.username().is_empty() || parsed.password().is_some();
            let has_qf = strip_query_and_fragment
                && (parsed.query().is_some() || parsed.fragment().is_some());
            if !has_userinfo && !has_qf {
                return None;
            }
            if has_userinfo
                && (parsed.set_username("").is_err() || parsed.set_password(None).is_err())
            {
                return Some(placeholder.to_owned());
            }
            if strip_query_and_fragment {
                parsed.set_query(None);
                parsed.set_fragment(None);
            }
            Some(parsed.to_string())
        }
        Err(_) => {
            let sensitive = raw.contains('@')
                || (strip_query_and_fragment && (raw.contains('?') || raw.contains('#')));
            sensitive.then(|| placeholder.to_owned())
        }
    }
}
