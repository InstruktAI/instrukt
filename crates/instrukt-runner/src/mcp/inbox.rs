//! Runner-owned OAuth sign-in, token storage, renewal lease, and revocation
//! contract for declared company mail inboxes (`inboxes.<key>` in `company.yaml`,
//! `project/instrukt/spec/feature/company/mail-arrival-events`).
//!
//! Delegates 100% of sign-in completion and token renewal to `_oauth`'s single
//! `complete_claimed_return` and `Renewal` implementations (`mcp-access`),
//! enforcing `named_return` RFC 9207 `iss` verification (Google advertises
//! `authorization_response_iss_parameter_supported: true`), OIDC `id_token` +
//! `nonce` + `userinfo` verification, offline-access refusal when an expiring
//! login lacks a refresh token, `checked = 0` post-renewal identity recheck,
//! `renewing_until` leasing, and `mcp_generations` fencing under the reserved
//! internal namespace `inbox:<key>` (unreachable from `instrukt mcp`).

use std::collections::BTreeSet;

use instrukt_core::config::{
    Admitted, CompanyInboxConfig, Configuration, SecretSource, SignInClient, resolve_secret_from,
};
use instrukt_core::digest::sha256_hex;
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::state_db::rusqlite::{OptionalExtension, params};
use instrukt_core::state_db::{StateCredentialKey, StateDb, StateDbError, StateRead};
use instrukt_outside::CallMeter;
use jiff::{SignedDuration, Timestamp};
use rmcp::transport::auth::AuthorizationMetadata;
use serde::Serialize;

use super::_discover::{DiscoveredAuth, DiscoveryReport};
use super::_issuer_proof::{IssuerProofPin, NewSignInRow, PendingSignIn};
use super::_oauth::{
    COMPANY_ITSELF, ClaimedReturn, LoginKey, OAuthTarget, Renewal, RenewalResult, StoredLogin,
    complete_claimed_return, revoke_direct, start_oauth_authorization,
};
use super::_registrations::{
    Registration, ensure_company_client_registration_named, random_base64url_256,
    return_address_for,
};
use super::_sign_in_store::SignInStore;
use super::_tokens::cached_login_usable;
use super::{CallLogin, McpError};

/// Optional loopback-only base URL override for Google OAuth endpoints in local tests.
pub const GOOGLE_OAUTH_URL_ENV: &str = "INSTRUKT_GOOGLE_OAUTH_URL";

const GOOGLE_ISSUER: &str = "https://accounts.google.com";
const GOOGLE_AUTH_ENDPOINT: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const GOOGLE_TOKEN_ENDPOINT: &str = "https://oauth2.googleapis.com/token";
const GOOGLE_JWKS_URI: &str = "https://www.googleapis.com/oauth2/v3/certs";
const GOOGLE_USERINFO_ENDPOINT: &str = "https://openidconnect.googleapis.com/v1/userinfo";
const GOOGLE_REVOCATION_ENDPOINT: &str = "https://oauth2.googleapis.com/revoke";
const GMAIL_READONLY_SCOPE: &str = "https://www.googleapis.com/auth/gmail.readonly";
const INBOX_SIGN_IN_TTL_SECS: i64 = 15 * 60;

/// Reserved internal `mcp_*` server namespace for one company inbox.
/// Contains `:` which is invalid in `ProjectSlug`, so it cannot collide with
/// or be listed by `instrukt mcp`.
pub fn inbox_server_namespace(inbox: &ProjectSlug) -> String {
    format!("inbox:{}", inbox.as_str())
}

/// Returns `true` when `raw` is a credential-free loopback HTTP URL
/// (`http://127.0.0.1...`, `http://localhost...`, or `http://[::1]...`).
pub fn is_loopback_http_url(raw: &str) -> bool {
    let Ok(url) = url::Url::parse(raw) else {
        return false;
    };
    if url.scheme() != "http" || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    matches!(
        url.host_str(),
        Some("127.0.0.1" | "localhost" | "[::1]" | "::1")
    )
}

/// Public non-secret registration summary printed by `instrukt company mail clients`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InboxClientRegistration {
    pub inbox: String,
    pub address: String,
    pub client_id: String,
    pub return_id: String,
    pub return_address: Option<String>,
}

/// Public non-secret sign-in initiation output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InboxSignInStart {
    pub inbox: String,
    pub address: String,
    pub authorize_url: String,
    pub return_address: String,
    pub expires_at: String,
}

/// Public non-secret login state reported by `instrukt company mail status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum InboxLoginState {
    SignedIn {
        account: String,
        expires_at: Option<String>,
    },
    Pending {
        expires_at: String,
    },
    Needed,
}

/// Result of attempting to complete one pending inbox sign-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxSignInCompletion {
    NoPending,
    WaitingForReturn,
    Completed,
}

/// Outcome of acquiring a usable access token for a company inbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InboxAccessTokenError {
    NotSignedIn,
    Revoked(String),
    Transient(String),
}

fn inbox_scopes() -> Vec<String> {
    vec![
        GMAIL_READONLY_SCOPE.to_owned(),
        "openid".to_owned(),
        "email".to_owned(),
    ]
}

fn google_oauth_auth(
    server_ns: &str,
    caller: &str,
    meter: Option<&CallMeter>,
) -> Result<DiscoveredAuth, McpError> {
    let (issuer, authorize_url, token_url, jwks_uri, userinfo_url, revocation_url) =
        match std::env::var(GOOGLE_OAUTH_URL_ENV) {
            Ok(raw) if !raw.trim().is_empty() => {
                let trimmed = raw.trim().trim_end_matches('/');
                if !is_loopback_http_url(trimmed) {
                    return Err(McpError::Server {
                        server: server_ns.to_owned(),
                        cause: "INSTRUKT_GOOGLE_OAUTH_URL must be a loopback http URL".into(),
                    });
                }
                (
                    trimmed.to_owned(),
                    format!("{trimmed}/authorize"),
                    format!("{trimmed}/token"),
                    format!("{trimmed}/certs"),
                    format!("{trimmed}/userinfo"),
                    format!("{trimmed}/revoke"),
                )
            }
            _ => (
                GOOGLE_ISSUER.to_owned(),
                GOOGLE_AUTH_ENDPOINT.to_owned(),
                GOOGLE_TOKEN_ENDPOINT.to_owned(),
                GOOGLE_JWKS_URI.to_owned(),
                GOOGLE_USERINFO_ENDPOINT.to_owned(),
                GOOGLE_REVOCATION_ENDPOINT.to_owned(),
            ),
        };
    let mut metadata = AuthorizationMetadata::default();
    metadata.issuer = Some(issuer.clone());
    metadata.authorization_endpoint = authorize_url;
    metadata.token_endpoint = token_url;
    metadata.jwks_uri = Some(jwks_uri);
    metadata.code_challenge_methods_supported = Some(vec!["S256".to_owned()]);
    metadata.additional_fields.insert(
        "authorization_response_iss_parameter_supported".to_owned(),
        serde_json::Value::Bool(true),
    );
    metadata.additional_fields.insert(
        "userinfo_endpoint".to_owned(),
        serde_json::Value::String(userinfo_url),
    );
    metadata.additional_fields.insert(
        "revocation_endpoint".to_owned(),
        serde_json::Value::String(revocation_url),
    );
    metadata.additional_fields.insert(
        "token_endpoint_auth_methods_supported".to_owned(),
        serde_json::json!(["client_secret_post", "client_secret_basic"]),
    );
    let report = DiscoveryReport {
        url: issuer.clone(),
        resource: Some(issuer.clone()),
        authorization_servers: vec![issuer.clone()],
        issuer: Some(issuer.clone()),
        scopes_supported: inbox_scopes(),
        registration_supported: false,
        pkce_s256_supported: true,
        iss_parameter_supported: true,
        openid_provider: true,
        signed_return_offered: false,
        ema_jwt_bearer_supported: false,
    };
    Ok(DiscoveredAuth {
        initial_scopes: inbox_scopes(),
        report,
        metadata,
        issuer,
        meter: meter.cloned(),
        service: "google-oauth".to_owned(),
        caller: caller.to_owned(),
    })
}

fn as_sign_in_client(inbox: &CompanyInboxConfig) -> SignInClient {
    SignInClient {
        id: inbox.client.id.clone(),
        secret: Some(inbox.client.secret.clone()),
        signed_return: false,
    }
}

fn resolve_inbox_secret(
    home: &Home,
    company: &ProjectSlug,
    inbox: &CompanyInboxConfig,
) -> Result<String, McpError> {
    let source = SecretSource::Company(company.clone());
    let secret = resolve_secret_from(home, &source, &inbox.client.secret)?;
    let trimmed = secret.trim().to_owned();
    if trimmed.is_empty() {
        return Err(McpError::Server {
            server: inbox_server_namespace(&inbox.key),
            cause: format!("inbox `{}` OAuth client secret is blank", inbox.key),
        });
    }
    Ok(trimmed)
}

fn ensure_registration_inner(
    home: &Home,
    company: &ProjectSlug,
    inbox: &CompanyInboxConfig,
    issuer: &str,
    now: Timestamp,
) -> Result<(Registration, Option<String>), McpError> {
    let server_ns = inbox_server_namespace(&inbox.key);
    let global = Configuration::load_global(home)?;
    let ingress_url = global.ingress_url()?;
    let client = as_sign_in_client(inbox);
    let reg = ensure_company_client_registration_named(
        home,
        company,
        &server_ns,
        &client,
        issuer,
        ingress_url.as_deref(),
        now,
    )?;
    let return_address = ingress_url
        .as_deref()
        .map(|base| return_address_for(Some(base), &reg.return_id));
    Ok((reg, return_address))
}

fn inbox_target<'a>(server_ns: &'a str, issuer: &'a str, address: &'a str) -> OAuthTarget<'a> {
    OAuthTarget {
        server_name: server_ns,
        resource: issuer,
        company_account: Some(address),
        identity: None,
    }
}

fn no_sign_in_dm(_: super::SignInDirectMessage<'_>) -> Result<(), String> {
    Ok(())
}

/// Ensures a stable registration row exists in `mcp_registrations` for
/// `(company, inbox:<key>)`, retiring any stale registration whose client ID
/// or secret digest changed (advancing `mcp_generations`).
pub fn ensure_inbox_registration(
    home: &Home,
    company: &ProjectSlug,
    inbox: &CompanyInboxConfig,
    now: Timestamp,
) -> Result<InboxClientRegistration, McpError> {
    let server_ns = inbox_server_namespace(&inbox.key);
    let auth = google_oauth_auth(&server_ns, "mail_inbox.oauth.register", None)?;
    let (reg, return_address) = ensure_registration_inner(home, company, inbox, &auth.issuer, now)?;
    Ok(InboxClientRegistration {
        inbox: inbox.key.to_string(),
        address: inbox.address.clone(),
        client_id: reg.client_id,
        return_id: reg.return_id,
        return_address,
    })
}

/// Starts an interactive PKCE `S256` OAuth sign-in flow for the company inbox's
/// designated `address` through `rmcp::transport::auth::AuthorizationManager`,
/// pinning `IssuerProofPin::named_return` and an OIDC `nonce`.
pub fn start_inbox_sign_in(
    home: &Home,
    company: &ProjectSlug,
    inbox: &CompanyInboxConfig,
    now: Timestamp,
) -> Result<InboxSignInStart, McpError> {
    let server_ns = inbox_server_namespace(&inbox.key);
    let auth = google_oauth_auth(&server_ns, "mail_inbox.oauth.start", None)?;
    let (reg, return_address) = ensure_registration_inner(home, company, inbox, &auth.issuer, now)?;
    let Some(return_address) = return_address else {
        return Err(McpError::Server {
            server: server_ns,
            cause: "global `ingress.url` must be configured before starting company inbox sign-in"
                .into(),
        });
    };
    let client_secret = resolve_inbox_secret(home, company, inbox)?;
    let scopes = inbox_scopes();
    let scope_param = scopes.join(" ");
    let nonce = random_base64url_256()?;
    let extra = [
        ("nonce", nonce.as_str()),
        ("access_type", "offline"),
        ("prompt", "consent"),
        ("login_hint", inbox.address.as_str()),
    ];
    let (auth_link, state, code_verifier) = start_oauth_authorization(
        &auth.issuer,
        &auth,
        &reg,
        Some(client_secret.as_str()),
        &scopes,
        &extra,
        false,
    )?;
    let state_digest = sha256_hex(state.as_bytes());
    let expires_at = now
        .checked_add(SignedDuration::from_secs(INBOX_SIGN_IN_TTL_SECS))
        .unwrap_or(now);
    let state_key = StateCredentialKey::ensure(home)?;
    let encrypted_code_verifier = state_key.encrypt(
        instrukt_core::state_db::CredentialAad::McpSignInCodeVerifier {
            state_digest: &state_digest,
        },
        &code_verifier,
    )?;
    let pin = IssuerProofPin::named_return(&auth.issuer);
    let login_key = LoginKey::new(company, COMPANY_ITSELF, &server_ns);

    let mut db = StateDb::open(home)?;
    let path = db.path().to_path_buf();
    let outcome: Result<(), String> = db.write::<_, StateDbError>(|tx| {
        if !reg.active(tx, &path)? {
            return Ok(Err(
                "inbox registration changed while starting sign-in".into()
            ));
        }
        let generation = login_key.current_generation(tx, &path)?;
        login_key.expire(tx, &path, now, None)?;
        tx.execute(
            "UPDATE mcp_sign_ins
             SET state = 'cancelled', closed_at = ?1, code_verifier = NULL, nonce = NULL
             WHERE company = ?2 AND person = ?3 AND server = ?4 AND state = 'open'",
            params![
                now.to_string(),
                company.as_str(),
                COMPANY_ITSELF,
                server_ns.as_str()
            ],
        )
        .map_err(StateDbError::sqlite(&path))?;
        PendingSignIn::insert_new(
            tx,
            &path,
            NewSignInRow {
                state_digest: &state_digest,
                company: login_key.company,
                person: login_key.person,
                server: login_key.server,
                return_id: &reg.return_id,
                resource: &auth.issuer,
                scopes: &scope_param,
                generation,
                speaker: None,
                account: Some(&inbox.address),
                code_verifier: &code_verifier,
                encrypted_code_verifier: &encrypted_code_verifier,
                nonce: Some(&nonce),
                created_at: now,
                expires_at,
                pin,
            },
        )?;
        Ok(Ok(()))
    })?;
    outcome.map_err(|cause| McpError::Server {
        server: server_ns,
        cause,
    })?;

    Ok(InboxSignInStart {
        inbox: inbox.key.to_string(),
        address: inbox.address.clone(),
        authorize_url: auth_link,
        return_address,
        expires_at: expires_at.to_string(),
    })
}

/// Returns the current generation counter in `mcp_generations` for `(company, inbox)`.
pub fn current_inbox_generation(
    home: &Home,
    company: &ProjectSlug,
    inbox: &ProjectSlug,
) -> Result<i64, McpError> {
    let server_ns = inbox_server_namespace(inbox);
    let login_key = LoginKey::new(company, COMPANY_ITSELF, &server_ns);
    let Some(read) = StateRead::open(home)? else {
        return Ok(0);
    };
    Ok(login_key.current_generation(read.conn(), read.path())?)
}

/// Clears a provider-rejected inbox login locally (deleting `mcp_logins` and
/// advancing `mcp_generations`) so the inbox enters the held unsigned state
/// with zero recurring charged calls until re-authorized.
pub fn clear_revoked_inbox_login(
    home: &Home,
    company: &ProjectSlug,
    inbox: &ProjectSlug,
    now: Timestamp,
) -> Result<i64, McpError> {
    let server_ns = inbox_server_namespace(inbox);
    let login_key = LoginKey::new(company, COMPANY_ITSELF, &server_ns);
    let mut db = StateDb::open(home)?;
    let path = db.path().to_path_buf();
    let generation = db.write::<_, StateDbError>(|tx| {
        login_key.clear(tx, &path, now)?;
        login_key.current_generation(tx, &path)
    })?;
    Ok(generation)
}

/// Clears any stored login, advances `mcp_generations`, cancels open/exchanging
/// sign-ins, and attempts best-effort RFC 7009 revocation when no other login
/// shares the provider grant.
pub fn sign_out_inbox(
    home: &Home,
    company: &ProjectSlug,
    inbox: &ProjectSlug,
    now: Timestamp,
    meter: Option<&CallMeter>,
) -> Result<bool, McpError> {
    let server_ns = inbox_server_namespace(inbox);
    let login_key = LoginKey::new(company, COMPANY_ITSELF, &server_ns);
    let (raw_login, affected) = {
        let mut db = StateDb::open(home)?;
        let path = db.path().to_path_buf();
        db.write::<_, StateDbError>(|tx| {
            let existing = login_key.query_raw_login(tx, &path)?;
            let count = login_key.clear(tx, &path, now)?;
            Ok((existing, count))
        })?
    };

    if let Some(raw) = raw_login {
        match StateCredentialKey::load(home).and_then(|key| login_key.decrypt_login(raw, &key)) {
            Ok(login) => {
                best_effort_revoke_inbox_login(home, company, inbox, login_key, &login, meter);
            }
            Err(error) => {
                tracing::warn!(
                    target: "instrukt_runner::mcp",
                    event = "inbox_sign_out_revocation_skipped",
                    company = %company,
                    inbox = %inbox,
                    reason = %error,
                    "skipping best-effort OAuth revocation for undecryptable inbox login"
                );
            }
        }
    }

    Ok(affected > 0)
}

fn best_effort_revoke_inbox_login(
    home: &Home,
    company: &ProjectSlug,
    inbox_key: &ProjectSlug,
    login_key: LoginKey<'_>,
    login: &StoredLogin,
    meter: Option<&CallMeter>,
) {
    let Ok(cfg) = Configuration::load_company(home, company) else {
        return;
    };
    let Ok(inboxes) = cfg.inboxes() else {
        return;
    };
    let Some(inbox) = inboxes.into_iter().find(|i| &i.key == inbox_key) else {
        return;
    };
    let Ok(auth) = google_oauth_auth(login_key.server, "mail_inbox.oauth.sign_out", meter) else {
        return;
    };
    if login_key.shares_grant(home, &auth.issuer, login.account.as_deref()) {
        return;
    }
    let source = SecretSource::Company(company.clone());
    let Ok(client_id) = resolve_secret_from(home, &source, &inbox.client.id) else {
        return;
    };
    let Ok(client_secret) = resolve_secret_from(home, &source, &inbox.client.secret) else {
        return;
    };
    revoke_direct(
        &auth,
        client_id.trim(),
        Some(client_secret.trim()),
        login.refresh_token.as_deref(),
        &login.access_token,
    );
}

/// Returns the non-secret login status for `(company, inbox)`.
pub fn inbox_login_state(
    home: &Home,
    company: &ProjectSlug,
    inbox: &ProjectSlug,
    now: Timestamp,
) -> Result<InboxLoginState, McpError> {
    let server_ns = inbox_server_namespace(inbox);
    let Some(read) = StateRead::open(home)? else {
        return Ok(InboxLoginState::Needed);
    };
    let login: Option<(Option<String>, Option<String>)> = read
        .conn()
        .query_row(
            "SELECT account, expires_at FROM mcp_logins
             WHERE company = ?1 AND person = ?2 AND server = ?3",
            params![company.as_str(), COMPANY_ITSELF, server_ns.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(StateDbError::sqlite(read.path()))?;
    if let Some((account, expires_at)) = login {
        return Ok(InboxLoginState::SignedIn {
            account: account.unwrap_or_default(),
            expires_at,
        });
    }
    let open: Option<String> = read
        .conn()
        .query_row(
            "SELECT expires_at FROM mcp_sign_ins
             WHERE company = ?1 AND person = ?2 AND server = ?3 AND state IN ('open', 'exchanging')
             ORDER BY created_at DESC LIMIT 1",
            params![company.as_str(), COMPANY_ITSELF, server_ns.as_str()],
            |r| r.get(0),
        )
        .optional()
        .map_err(StateDbError::sqlite(read.path()))?;
    if let Some(exp) = open
        && exp.parse::<Timestamp>().is_ok_and(|ts| ts > now)
    {
        return Ok(InboxLoginState::Pending { expires_at: exp });
    }
    Ok(InboxLoginState::Needed)
}

/// Completes a pending OAuth sign-in for `(company, inbox)` directly through
/// `_oauth::complete_claimed_return` (shared single lifecycle).
pub fn complete_pending_inbox_sign_in(
    home: &Home,
    company: &ProjectSlug,
    inbox: &CompanyInboxConfig,
    meter: &CallMeter,
    now: Timestamp,
) -> Result<InboxSignInCompletion, McpError> {
    let server_ns = inbox_server_namespace(&inbox.key);
    let login_key = LoginKey::new(company, COMPANY_ITSELF, &server_ns);

    let has_candidate = {
        let Some(read) = StateRead::open(home)? else {
            return Ok(InboxSignInCompletion::NoPending);
        };
        read.conn()
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM mcp_sign_ins
                    WHERE company = ?1 AND person = ?2 AND server = ?3
                      AND state IN ('open', 'exchanging')
                )",
                params![company.as_str(), COMPANY_ITSELF, server_ns.as_str()],
                |r| r.get::<_, bool>(0),
            )
            .map_err(StateDbError::sqlite(read.path()))?
    };
    if !has_candidate {
        return Ok(InboxSignInCompletion::NoPending);
    }

    let state_key = StateCredentialKey::load(home)?;
    let pending = {
        let mut db = StateDb::open(home)?;
        let path = db.path().to_path_buf();
        db.write::<_, StateDbError>(|tx| {
            login_key.expire(tx, &path, now, None)?;
            PendingSignIn::load_existing(
                tx,
                &path,
                login_key.company,
                login_key.person,
                login_key.server,
                &state_key,
            )
        })?
        .transpose()
        .map_err(|cause| McpError::Server {
            server: server_ns.clone(),
            cause,
        })?
    };
    let Some(pending) = pending else {
        return Ok(InboxSignInCompletion::NoPending);
    };
    if pending.exchanging {
        return Ok(InboxSignInCompletion::WaitingForReturn);
    }

    let global = Configuration::load_global(home)?;
    let store = SignInStore::open(&global).map_err(|error| McpError::Server {
        server: server_ns.clone(),
        cause: format!("cluster sign-in return store unavailable: {error}"),
    })?;
    let has_return = store
        .has_return(&pending.state_digest)
        .map_err(|error| McpError::Server {
            server: server_ns.clone(),
            cause: format!("failed checking sign-in return store: {error}"),
        })?;
    if !has_return {
        return Ok(InboxSignInCompletion::WaitingForReturn);
    }

    let auth = google_oauth_auth(&server_ns, "mail_inbox.oauth.exchange", Some(meter))?;
    let (reg, _) = ensure_registration_inner(home, company, inbox, &auth.issuer, now)?;
    let client_secret = resolve_inbox_secret(home, company, inbox)?;
    let entry = store
        .claim(&pending.state_digest)
        .map_err(|error| McpError::Server {
            server: server_ns.clone(),
            cause: format!("failed claiming sign-in return: {error}"),
        })?;
    let Some(entry) = entry else {
        return Ok(InboxSignInCompletion::WaitingForReturn);
    };

    let claimed = ClaimedReturn {
        login_key,
        target: inbox_target(&server_ns, &auth.issuer, &inbox.address),
        auth: &auth,
        registration: &reg,
        client_secret: Some(client_secret.as_str()),
        sign_in_dm: &no_sign_in_dm,
    };
    let _ = complete_claimed_return(home, claimed, &pending, entry, Some(now))?;
    Ok(InboxSignInCompletion::Completed)
}

/// Completes pending OAuth sign-ins for every declared company inbox across
/// `admitted` (including `enabled: false` inboxes during onboarding) and
/// returns the `(company, inbox)` pairs that just completed so callers can
/// immediately run catch-up on enabled inboxes.
pub fn complete_pending_inbox_sign_ins(
    home: &Home,
    admitted: &Admitted,
    meter: &CallMeter,
    now: Timestamp,
) -> BTreeSet<(ProjectSlug, ProjectSlug)> {
    let mut completed = BTreeSet::new();
    let pending_keys: BTreeSet<(String, String)> = {
        let read = match StateRead::open(home) {
            Ok(Some(read)) => read,
            Ok(None) => return completed,
            Err(error) => {
                tracing::warn!(
                    target: "instrukt_runner::mcp",
                    event = "inbox_sign_in_scan_failed",
                    %error,
                );
                return completed;
            }
        };
        let mut stmt = match read.conn().prepare(
            "SELECT DISTINCT company, server FROM mcp_sign_ins
             WHERE company != '' AND person = '' AND server LIKE 'inbox:%'
               AND state = 'open' AND expires_at > ?1",
        ) {
            Ok(stmt) => stmt,
            Err(error) => {
                tracing::warn!(
                    target: "instrukt_runner::mcp",
                    event = "inbox_sign_in_scan_failed",
                    %error,
                );
                return completed;
            }
        };
        let rows = match stmt.query_map(params![now.to_string()], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        }) {
            Ok(rows) => rows,
            Err(error) => {
                tracing::warn!(
                    target: "instrukt_runner::mcp",
                    event = "inbox_sign_in_scan_failed",
                    %error,
                );
                return completed;
            }
        };
        rows.filter_map(Result::ok).collect()
    };
    if pending_keys.is_empty() {
        return completed;
    }

    for company in admitted.companies() {
        for inbox in &company.inboxes {
            let server_ns = inbox_server_namespace(&inbox.key);
            if !pending_keys.contains(&(company.name.as_str().to_owned(), server_ns)) {
                continue;
            }
            match complete_pending_inbox_sign_in(home, &company.name, inbox, meter, now) {
                Ok(InboxSignInCompletion::Completed) => {
                    completed.insert((company.name.clone(), inbox.key.clone()));
                }
                Ok(InboxSignInCompletion::NoPending | InboxSignInCompletion::WaitingForReturn) => {}
                Err(error) => {
                    tracing::warn!(
                        target: "instrukt_runner::mcp",
                        event = "company_inbox_sign_in_complete_failed",
                        company = %company.name,
                        inbox = %inbox.key,
                        %error
                    );
                }
            }
        }
    }
    completed
}

/// Acquires a valid bearer access token for `(company, inbox)` through
/// runner-owned `mcp_logins`, completing any pending return first and renewing
/// directly through `_oauth::Renewal` (shared single lifecycle).
pub fn valid_inbox_access_token(
    home: &Home,
    company: &ProjectSlug,
    inbox: &CompanyInboxConfig,
    meter: &CallMeter,
    now: Timestamp,
    rejected_access_token: Option<&str>,
) -> Result<String, InboxAccessTokenError> {
    let completion_err = match complete_pending_inbox_sign_in(home, company, inbox, meter, now) {
        Ok(_) => None,
        Err(error) => {
            tracing::warn!(
                target: "instrukt_runner::mcp",
                event = "company_inbox_sign_in_complete_failed",
                company = %company,
                inbox = %inbox.key,
                %error
            );
            Some(error)
        }
    };

    let server_ns = inbox_server_namespace(&inbox.key);
    let login_key = LoginKey::new(company, COMPANY_ITSELF, &server_ns);
    let auth = google_oauth_auth(&server_ns, "mail_inbox.oauth.refresh", Some(meter))
        .map_err(|e| InboxAccessTokenError::Transient(e.to_string()))?;
    let (reg, _) = ensure_registration_inner(home, company, inbox, &auth.issuer, now)
        .map_err(|e| InboxAccessTokenError::Transient(e.to_string()))?;

    let (generation, raw_cached) = match StateRead::open(home)
        .map_err(|e| InboxAccessTokenError::Transient(format!("state read failed: {e}")))?
    {
        Some(read) => (
            login_key
                .current_generation(read.conn(), read.path())
                .map_err(|e| InboxAccessTokenError::Transient(e.to_string()))?,
            login_key
                .query_raw_login(read.conn(), read.path())
                .map_err(|e| InboxAccessTokenError::Transient(e.to_string()))?,
        ),
        None => (0, None),
    };

    let Some(raw) = raw_cached else {
        return Err(match completion_err {
            Some(err) => InboxAccessTokenError::Revoked(err.to_string()),
            None => InboxAccessTokenError::NotSignedIn,
        });
    };

    let cipher = StateCredentialKey::load(home)
        .map_err(|e| InboxAccessTokenError::Transient(format!("state key unavailable: {e}")))?;
    let row = login_key
        .decrypt_login(raw, &cipher)
        .map_err(|e| InboxAccessTokenError::Revoked(format!("cannot decrypt inbox login: {e}")))?;

    if row.return_id != reg.return_id
        || row.resource != auth.issuer
        || row
            .account
            .as_deref()
            .is_some_and(|acct| !acct.eq_ignore_ascii_case(&inbox.address))
    {
        if let Err(error) = clear_revoked_inbox_login(home, company, &inbox.key, now) {
            tracing::warn!(
                target: "instrukt_runner::mcp",
                event = "inbox_mismatched_login_clear_failed",
                company = %company,
                inbox = %inbox.key,
                %error,
            );
        }
        return Err(InboxAccessTokenError::Revoked(
            "stored inbox login no longer matches configured inbox registration or address".into(),
        ));
    }

    if cached_login_usable(
        &row.access_token,
        row.checked,
        row.expires_at.as_deref(),
        rejected_access_token,
        now,
    ) {
        return Ok(row.access_token);
    }

    let client_secret = resolve_inbox_secret(home, company, inbox)
        .map_err(|e| InboxAccessTokenError::Transient(e.to_string()))?;

    let renewal = Renewal {
        key: login_key,
        home,
        generation,
        target: inbox_target(&server_ns, &auth.issuer, &inbox.address),
        auth: &auth,
        registration: &reg,
        client_secret: Some(client_secret.as_str()),
        rejected: rejected_access_token,
        spent: false,
        now: Some(now),
    };
    match renewal.try_refresh_login() {
        Ok(RenewalResult::Ready(CallLogin::Ready(ready))) => ready
            .authorization
            .and_then(|v| v.strip_prefix("Bearer ").map(str::to_owned))
            .ok_or_else(|| {
                InboxAccessTokenError::Transient("renewed login omitted bearer token".into())
            }),
        Ok(RenewalResult::Ready(CallLogin::Consent(_))) | Ok(RenewalResult::Removed(_)) => {
            Err(InboxAccessTokenError::Revoked(
                "inbox OAuth login was rejected or failed identity recheck during renewal".into(),
            ))
        }
        Err(error) => Err(InboxAccessTokenError::Transient(error.to_string())),
    }
}
