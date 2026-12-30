//! Runner-owned OAuth sign-in, token storage, renewal lease, and revocation
//! contract for declared company mail inboxes (`inboxes.<key>` in `company.yaml`,
//! `project/instrukt/spec/feature/company/mail-arrival-events`).
//!
//! Owns every read and write to `mcp_registrations`, `mcp_logins`,
//! `mcp_sign_ins`, and `mcp_generations` for the reserved internal namespace
//! `inbox:<key>` (never exposed by `instrukt mcp list|list-tools|call`),
//! delegating OAuth PKCE URL generation, code exchange, refresh, and RFC 7009
//! revocation to `rmcp::transport::auth::AuthorizationManager` and `oauth2`.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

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
use super::_issuer_proof::{ClaimedReturnAction, IssuerProofPin, NewSignInRow, PendingSignIn};
use super::_oauth::{
    COMPANY_ITSELF, EXCHANGE_LIFETIME_SECS, LoginKey, RefreshOutcome, SIGN_IN_WAIT_SECS,
    StoredLogin, close_sign_in_failure, exchange_code_via_rmcp, fetch_userinfo_json,
    parse_token_response, refresh_via_rmcp, revoke_direct, start_oauth_authorization,
    verify_userinfo_claims,
};
use super::_registrations::{
    Registration, ensure_company_client_registration_named, return_address_for,
};
use super::_sign_in_store::SignInStore;
use super::_tokens::{cached_login_usable, is_token_fresh};
use super::McpError;

/// Optional loopback-only base URL override for Google OAuth endpoints in local tests.
pub const GOOGLE_OAUTH_URL_ENV: &str = "INSTRUKT_GOOGLE_OAUTH_URL";

const GOOGLE_ISSUER: &str = "https://accounts.google.com";
const GOOGLE_AUTH_ENDPOINT: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const GOOGLE_TOKEN_ENDPOINT: &str = "https://oauth2.googleapis.com/token";
const GOOGLE_USERINFO_ENDPOINT: &str = "https://openidconnect.googleapis.com/v1/userinfo";
const GOOGLE_REVOCATION_ENDPOINT: &str = "https://oauth2.googleapis.com/revoke";
const GMAIL_READONLY_SCOPE: &str = "https://www.googleapis.com/auth/gmail.readonly";
const INBOX_SIGN_IN_TTL_SECS: i64 = 15 * 60;
const RENEW_LEASE_SECS: i64 = 90;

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
    let (issuer, authorize_url, token_url, userinfo_url, revocation_url) =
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
                    format!("{trimmed}/userinfo"),
                    format!("{trimmed}/revoke"),
                )
            }
            _ => (
                GOOGLE_ISSUER.to_owned(),
                GOOGLE_AUTH_ENDPOINT.to_owned(),
                GOOGLE_TOKEN_ENDPOINT.to_owned(),
                GOOGLE_USERINFO_ENDPOINT.to_owned(),
                GOOGLE_REVOCATION_ENDPOINT.to_owned(),
            ),
        };
    let mut metadata = AuthorizationMetadata::default();
    metadata.issuer = Some(issuer.clone());
    metadata.authorization_endpoint = authorize_url;
    metadata.token_endpoint = token_url;
    metadata.code_challenge_methods_supported = Some(vec!["S256".to_owned()]);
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
        iss_parameter_supported: false,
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

/// Ensures a stable registration row exists in `mcp_registrations` for
/// `(company, inbox:<key>)`, retiring any stale registration whose client ID
/// or secret digest changed (advancing `mcp_generations` via runner's
/// registration retirement contract).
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
/// designated `address` through `rmcp::transport::auth::AuthorizationManager`.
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
    let extra = [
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
    let pin = IssuerProofPin::accepted(&auth.issuer);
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
                nonce: None,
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

/// Completes a pending OAuth sign-in for `(company, inbox)` using runner's
/// `open -> exchanging -> completed` state machine, generation fencing,
/// `IssuerProofPin` validation, `rmcp` code exchange, and OIDC email match.
pub fn complete_pending_inbox_sign_in(
    home: &Home,
    company: &ProjectSlug,
    inbox: &CompanyInboxConfig,
    meter: &CallMeter,
    now: Timestamp,
) -> Result<InboxSignInCompletion, McpError> {
    let server_ns = inbox_server_namespace(&inbox.key);
    let login_key = LoginKey::new(company, COMPANY_ITSELF, &server_ns);

    // Fast path: check read-only whether any open/exchanging row exists.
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

    let expected_account = pending
        .account
        .as_deref()
        .unwrap_or(&inbox.address)
        .trim()
        .to_lowercase();
    let state_digest = pending.state_digest.as_str();
    let exchange_by = now
        .checked_add(SignedDuration::from_secs(EXCHANGE_LIFETIME_SECS))
        .unwrap_or(now);

    let claimed = {
        let mut db = StateDb::open(home)?;
        let path = db.path().to_path_buf();
        db.write::<_, StateDbError>(|tx| {
            if login_key.current_generation(tx, &path)? != pending.generation
                || !reg.active(tx, &path)?
            {
                return Ok(false);
            }
            if !inbox.address.eq_ignore_ascii_case(&expected_account) {
                tx.execute(
                    "UPDATE mcp_sign_ins
                     SET state = 'cancelled', closed_at = ?2, code_verifier = NULL, nonce = NULL,
                         failure = 'the inbox address changed after the sign-in link was created'
                     WHERE state_digest = ?1 AND state = 'open'",
                    params![state_digest, now.to_string()],
                )
                .map_err(StateDbError::sqlite(&path))?;
                return Ok(false);
            }
            let changed = tx
                .execute(
                    "UPDATE mcp_sign_ins SET state = 'exchanging', expires_at = MIN(expires_at, ?9)
                     WHERE state_digest = ?1 AND state = 'open' AND expires_at > ?2
                       AND company = ?3 AND person = ?4 AND server = ?5
                       AND resource = ?6 AND return_id = ?7 AND generation = ?8",
                    params![
                        state_digest,
                        now.to_string(),
                        login_key.company,
                        login_key.person,
                        login_key.server,
                        auth.issuer,
                        reg.return_id,
                        pending.generation,
                        exchange_by.to_string(),
                    ],
                )
                .map_err(StateDbError::sqlite(&path))?;
            Ok(changed > 0)
        })?
    };
    if !claimed {
        return Err(McpError::Server {
            server: server_ns,
            cause: "inbox sign-in expired or was no longer open when its return arrived".into(),
        });
    }

    let fail = |state_name: &str, msg: String| {
        let _ = close_sign_in_failure(home, state_digest, state_name, &msg);
        McpError::Server {
            server: server_ns.clone(),
            cause: msg,
        }
    };

    let code = match pending
        .check_claimed_return_envelope(&reg.return_id, &entry)
        .map_err(|cause| fail("failed", cause))?
    {
        ClaimedReturnAction::Declined(err_code) => {
            let _ = close_sign_in_failure(home, state_digest, "declined", &err_code);
            return Err(McpError::Server {
                server: server_ns,
                cause: format!("authorization server declined inbox sign-in: {err_code}"),
            });
        }
        ClaimedReturnAction::Proceed { code, .. } => code,
    };
    let Some(verifier) = pending.code_verifier.as_deref() else {
        return Err(fail("failed", "missing PKCE code_verifier".into()));
    };

    let token_response = exchange_code_via_rmcp(
        &auth.issuer,
        &auth,
        &reg,
        Some(client_secret.as_str()),
        &pending.pin,
        state_digest,
        verifier,
        &code,
        entry.iss.as_deref(),
    )
    .map_err(|cause| fail("failed", cause))?;

    let parsed =
        parse_token_response(&token_response, now).map_err(|cause| fail("failed", cause))?;
    let access_token = parsed.access_token;
    let refresh_token = parsed.refresh_token;

    let discard = |account: Option<&str>| {
        if login_key.shares_grant(home, &auth.issuer, account) {
            return;
        }
        revoke_direct(
            &auth,
            &reg.client_id,
            Some(client_secret.as_str()),
            refresh_token.as_deref(),
            &access_token,
        );
    };

    let userinfo_endpoint = auth.userinfo_endpoint().ok_or_else(|| {
        fail(
            "failed",
            "Google OAuth metadata omits userinfo_endpoint".into(),
        )
    })?;
    let ui = fetch_userinfo_json(userinfo_endpoint, &access_token, &auth).map_err(|cause| {
        discard(None);
        fail("failed", cause)
    })?;
    let verified_email = verify_userinfo_claims(&ui, None)
        .map_err(|cause| {
            discard(None);
            fail("refused", cause)
        })?
        .trim()
        .to_lowercase();
    let subject = ui
        .get("sub")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);

    if verified_email != expected_account {
        discard(Some(&verified_email));
        return Err(fail(
            "refused",
            "inbox sign-in refused: authenticated account does not match configured company inbox address"
                .into(),
        ));
    }

    let (enc_access, enc_refresh) =
        login_key.encrypt_login_tokens(&state_key, &access_token, refresh_token.as_deref())?;

    enum Settlement {
        Saved,
        Expired,
        Cancelled,
    }
    let settlement = {
        let mut db = StateDb::open(home)?;
        let path = db.path().to_path_buf();
        db.write::<_, StateDbError>(|tx| {
            let settle_now = now;
            let settle_now_str = settle_now.to_string();
            login_key.expire(tx, &path, settle_now, Some(state_digest))?;
            let state: Option<String> = tx
                .query_row(
                    "SELECT state FROM mcp_sign_ins WHERE state_digest = ?1 AND generation = ?2",
                    params![state_digest, pending.generation],
                    |r| r.get(0),
                )
                .optional()
                .map_err(StateDbError::sqlite(&path))?;
            if state.as_deref() == Some("expired") {
                return Ok(Settlement::Expired);
            }
            if state.as_deref() != Some("exchanging")
                || login_key.current_generation(tx, &path)? != pending.generation
                || !reg.active(tx, &path)?
            {
                return Ok(Settlement::Cancelled);
            }
            tx.execute(
                "INSERT INTO mcp_logins
                 (company, person, server, resource, subject, return_id, access_token,
                  expires_at, checked, refresh_token, scopes, signed_in_at, renewed_at, renewing_until, account)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, ?9, ?10, ?11, NULL, NULL, ?12)
                 ON CONFLICT(company, person, server) DO UPDATE SET
                   resource = excluded.resource,
                   subject = excluded.subject,
                   return_id = excluded.return_id,
                   access_token = excluded.access_token,
                   expires_at = excluded.expires_at,
                   checked = 1,
                   refresh_token = COALESCE(excluded.refresh_token, mcp_logins.refresh_token),
                   scopes = excluded.scopes,
                   signed_in_at = excluded.signed_in_at,
                   renewed_at = NULL,
                   renewing_until = NULL,
                   account = excluded.account",
                params![
                    login_key.company,
                    login_key.person,
                    login_key.server,
                    auth.issuer,
                    subject,
                    reg.return_id,
                    enc_access,
                    parsed.expires_at,
                    enc_refresh,
                    parsed.granted_scopes.unwrap_or_else(|| inbox_scopes().join(" ")),
                    settle_now_str,
                    inbox.address,
                ],
            )
            .map_err(StateDbError::sqlite(&path))?;
            tx.execute(
                "UPDATE mcp_sign_ins
                 SET state = 'completed', closed_at = ?1, code_verifier = NULL, nonce = NULL,
                     failure = NULL, account = ?2
                 WHERE state_digest = ?3",
                params![settle_now_str, inbox.address, state_digest],
            )
            .map_err(StateDbError::sqlite(&path))?;
            Ok(Settlement::Saved)
        })?
    };

    match settlement {
        Settlement::Saved => Ok(InboxSignInCompletion::Completed),
        Settlement::Expired => {
            discard(Some(&verified_email));
            Err(McpError::Server {
                server: server_ns,
                cause: "inbox sign-in expired".into(),
            })
        }
        Settlement::Cancelled => {
            discard(Some(&verified_email));
            Err(McpError::Server {
                server: server_ns,
                cause: "inbox sign-in was cancelled by a sign-out".into(),
            })
        }
    }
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
/// under the `renewing_until` lease and `mcp_generations` fence via `rmcp`.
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

    renew_inbox_login(InboxRenewal {
        home,
        login_key,
        generation,
        auth: &auth,
        reg: &reg,
        client_secret: &client_secret,
        inbox_address: &inbox.address,
        rejected_access_token,
        cipher: &cipher,
        now,
    })
}

struct InboxRenewal<'a> {
    home: &'a Home,
    login_key: LoginKey<'a>,
    generation: i64,
    auth: &'a DiscoveredAuth,
    reg: &'a Registration,
    client_secret: &'a str,
    inbox_address: &'a str,
    rejected_access_token: Option<&'a str>,
    cipher: &'a StateCredentialKey,
    now: Timestamp,
}

fn renew_inbox_login(ctx: InboxRenewal<'_>) -> Result<String, InboxAccessTokenError> {
    let deadline = Instant::now() + Duration::from_secs(SIGN_IN_WAIT_SECS);
    let key = ctx.login_key;
    let claimed = loop {
        if Instant::now() >= deadline {
            return Err(InboxAccessTokenError::Transient(
                "timed out waiting for in-flight inbox token renewal".into(),
            ));
        }
        let read = StateRead::open(ctx.home)
            .map_err(|e| InboxAccessTokenError::Transient(e.to_string()))?
            .ok_or_else(|| InboxAccessTokenError::Revoked("inbox login removed".into()))?;
        if key
            .current_generation(read.conn(), read.path())
            .map_err(|e| InboxAccessTokenError::Transient(e.to_string()))?
            != ctx.generation
        {
            return Err(InboxAccessTokenError::Transient(
                "inbox login changed during renewal".into(),
            ));
        }
        let raw = key
            .query_raw_login(read.conn(), read.path())
            .map_err(|e| InboxAccessTokenError::Transient(e.to_string()))?
            .ok_or_else(|| InboxAccessTokenError::Revoked("inbox login removed".into()))?;
        drop(read);
        let mut row = key
            .decrypt_login(raw, ctx.cipher)
            .map_err(|e| InboxAccessTokenError::Revoked(e.to_string()))?;
        if row.return_id != ctx.reg.return_id
            || row.resource != ctx.auth.issuer
            || row
                .account
                .as_deref()
                .is_some_and(|a| !a.eq_ignore_ascii_case(ctx.inbox_address))
        {
            return Err(InboxAccessTokenError::Revoked(
                "inbox login changed during renewal".into(),
            ));
        }
        let check_now = ctx.now;
        if cached_login_usable(
            &row.access_token,
            row.checked,
            row.expires_at.as_deref(),
            ctx.rejected_access_token,
            check_now,
        ) && is_token_fresh(row.expires_at.as_deref(), ctx.now)
        {
            return Ok(row.access_token);
        }
        if row
            .renewing_until
            .as_deref()
            .and_then(|v| v.parse::<Timestamp>().ok())
            .is_some_and(|until| until > check_now)
        {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        }
        let until = check_now
            .checked_add(SignedDuration::from_secs(RENEW_LEASE_SECS))
            .unwrap_or(check_now)
            .to_string();
        let mut db =
            StateDb::open(ctx.home).map_err(|e| InboxAccessTokenError::Transient(e.to_string()))?;
        let path = db.path().to_path_buf();
        let acquired = db
            .write::<_, StateDbError>(|tx| {
                if key.current_generation(tx, &path)? != ctx.generation
                    || !ctx.reg.active(tx, &path)?
                {
                    return Err(StateDbError::invalid(
                        &path,
                        "inbox login or registration changed during renewal",
                    ));
                }
                let changed = tx
                    .execute(
                        "UPDATE mcp_logins SET renewing_until = ?1
                         WHERE company = ?2 AND person = ?3 AND server = ?4 AND return_id = ?5
                           AND access_token = ?6 AND refresh_token IS ?7 AND checked = ?8
                           AND renewing_until IS ?9",
                        params![
                            until,
                            key.company,
                            key.person,
                            key.server,
                            row.return_id,
                            row.raw_access_token,
                            row.raw_refresh_token,
                            row.checked,
                            row.renewing_until,
                        ],
                    )
                    .map_err(StateDbError::sqlite(&path))?;
                Ok(changed == 1)
            })
            .map_err(|e| InboxAccessTokenError::Transient(e.to_string()))?;
        if acquired {
            row.renewing_until = Some(until);
            break row;
        }
    };

    let release_lease = |row: &StoredLogin| {
        if let Ok(mut db) = StateDb::open(ctx.home) {
            let path = db.path().to_path_buf();
            if let Err(error) = db.write::<_, StateDbError>(|tx| {
                if key.current_generation(tx, &path)? != ctx.generation {
                    return Ok(());
                }
                tx.execute(
                    "UPDATE mcp_logins SET renewing_until = NULL
                     WHERE company = ?1 AND person = ?2 AND server = ?3
                       AND renewing_until IS ?4",
                    params![key.company, key.person, key.server, row.renewing_until],
                )
                .map_err(StateDbError::sqlite(&path))?;
                Ok(())
            }) {
                tracing::warn!(
                    target: "instrukt_runner::mcp",
                    event = "inbox_renewal_lease_release_failed",
                    company = key.company,
                    server = key.server,
                    %error
                );
            }
        }
    };

    let remove_revoked = |row: &StoredLogin| {
        if let Ok(mut db) = StateDb::open(ctx.home) {
            let path = db.path().to_path_buf();
            if let Err(error) = db.write::<_, StateDbError>(|tx| {
                if key.current_generation(tx, &path)? != ctx.generation
                    || !key.query_raw_login(tx, &path)?.is_some_and(|cur| {
                        cur.return_id == row.return_id
                            && cur.raw_access_token == row.raw_access_token
                            && cur.raw_refresh_token == row.raw_refresh_token
                            && cur.renewing_until == row.renewing_until
                    })
                {
                    return Ok(());
                }
                key.clear(tx, &path, ctx.now)?;
                Ok(())
            }) {
                tracing::warn!(
                    target: "instrukt_runner::mcp",
                    event = "inbox_revoked_login_clear_failed",
                    company = key.company,
                    server = key.server,
                    %error
                );
            }
        }
    };

    let Some(refresh_token) = claimed.refresh_token.as_deref() else {
        remove_revoked(&claimed);
        return Err(InboxAccessTokenError::Revoked(
            "inbox access token expired and no refresh token is stored".into(),
        ));
    };

    let parsed = match refresh_via_rmcp(
        &ctx.auth.issuer,
        ctx.auth,
        ctx.reg,
        Some(ctx.client_secret),
        &claimed.access_token,
        refresh_token,
    ) {
        RefreshOutcome::Refreshed(response) => parse_token_response(&response, ctx.now),
        RefreshOutcome::Rejected => {
            remove_revoked(&claimed);
            return Err(InboxAccessTokenError::Revoked(
                "inbox OAuth refresh token was rejected".into(),
            ));
        }
        RefreshOutcome::Failed(cause) => {
            release_lease(&claimed);
            return Err(InboxAccessTokenError::Transient(format!(
                "inbox token renewal failed: {cause}"
            )));
        }
    };

    let parsed = match parsed {
        Ok(val) => val,
        Err(cause) => {
            release_lease(&claimed);
            return Err(InboxAccessTokenError::Transient(format!(
                "invalid inbox token renewal response: {cause}"
            )));
        }
    };

    let rotated = parsed.refresh_token.as_deref().unwrap_or(refresh_token);
    let (enc_access, enc_refresh) =
        match key.encrypt_login_tokens(ctx.cipher, &parsed.access_token, Some(rotated)) {
            Ok(pair) => pair,
            Err(error) => {
                release_lease(&claimed);
                return Err(InboxAccessTokenError::Transient(error.to_string()));
            }
        };

    let mut db =
        StateDb::open(ctx.home).map_err(|e| InboxAccessTokenError::Transient(e.to_string()))?;
    let path = db.path().to_path_buf();
    let settled = db
        .write::<_, StateDbError>(|tx| {
            if key.current_generation(tx, &path)? != ctx.generation
                || !key.query_raw_login(tx, &path)?.is_some_and(|cur| {
                    cur.return_id == claimed.return_id
                        && cur.raw_access_token == claimed.raw_access_token
                        && cur.raw_refresh_token == claimed.raw_refresh_token
                        && cur.renewing_until == claimed.renewing_until
                })
            {
                return Ok(false);
            }
            tx.execute(
                "UPDATE mcp_logins
                 SET access_token = ?4, expires_at = ?5, refresh_token = ?6,
                     scopes = COALESCE(?7, scopes), renewed_at = ?8, checked = 1,
                     renewing_until = NULL
                 WHERE company = ?1 AND person = ?2 AND server = ?3",
                params![
                    key.company,
                    key.person,
                    key.server,
                    enc_access,
                    parsed.expires_at,
                    enc_refresh,
                    parsed.granted_scopes,
                    ctx.now.to_string(),
                ],
            )
            .map_err(StateDbError::sqlite(&path))?;
            Ok(true)
        })
        .map_err(|e| InboxAccessTokenError::Transient(e.to_string()))?;

    if !settled {
        if parsed.refresh_token.is_some()
            && rotated != refresh_token
            && !key.shares_grant(ctx.home, &ctx.auth.issuer, claimed.account.as_deref())
        {
            revoke_direct(
                ctx.auth,
                &ctx.reg.client_id,
                Some(ctx.client_secret),
                Some(rotated),
                &parsed.access_token,
            );
        }
        return Err(InboxAccessTokenError::Transient(
            "inbox login changed while committing renewal".into(),
        ));
    }

    Ok(parsed.access_token)
}
