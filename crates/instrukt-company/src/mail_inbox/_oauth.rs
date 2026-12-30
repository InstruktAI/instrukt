//! Dedicated company inbox OAuth login lifecycle
//! (`project/instrukt/spec/feature/company/mail-arrival-events`,
//! `project/instrukt/adr/0014-direct-gmail-rest-client-for-company-inboxes`).
//!
//! Stores inbox OAuth registrations, encrypted access/refresh tokens, and open
//! sign-ins inside `state/instrukt.db`'s existing `mcp_registrations`,
//! `mcp_logins`, and `mcp_sign_ins` tables under the reserved internal server
//! namespace `inbox:<key>` (unreachable from `instrukt mcp list|list-tools|call`),
//! encrypted at rest under `INSTRUKT_STATE_KEY` (`AES-256-GCM`), pinned to
//! `gmail.readonly` + `openid` + `email` with offline access and exact email
//! matching against `inboxes.<key>.address`.

use std::time::Duration;

use base64::Engine as _;
use instrukt_core::config::{CompanyInboxConfig, Configuration, SecretSource, resolve_secret_from};
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::state_db::rusqlite::{OptionalExtension, params};
use instrukt_core::state_db::{CredentialAad, StateCredentialKey, StateDb, StateRead};
use instrukt_outside::http::{
    ClientConfig, build_direct_single_send_client, read_bounded_body, send_metered,
};
use instrukt_outside::{CallKey, CallMeter, ChargeRule};
use instrukt_runner::mcp::{SignInStore, StoreOutcome};
use jiff::{SignedDuration, Timestamp};
use ring::rand::{SecureRandom as _, SystemRandom};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Optional loopback-only base URL override for Google OAuth endpoints in local tests.
/// When set (e.g. `http://127.0.0.1:<port>`), authorization uses `<base>/authorize`,
/// token exchange uses `<base>/token`, and userinfo uses `<base>/userinfo`.
pub const GOOGLE_OAUTH_URL_ENV: &str = "INSTRUKT_GOOGLE_OAUTH_URL";

const GOOGLE_ISSUER: &str = "https://accounts.google.com";
const GOOGLE_AUTH_ENDPOINT: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const GOOGLE_TOKEN_ENDPOINT: &str = "https://oauth2.googleapis.com/token";
const GOOGLE_USERINFO_ENDPOINT: &str = "https://openidconnect.googleapis.com/v1/userinfo";
const GMAIL_READONLY_SCOPES: &str = "https://www.googleapis.com/auth/gmail.readonly openid email";
const SIGN_IN_TTL_SECS: i64 = 15 * 60;
const REFRESH_LEAD_SECS: i64 = 120;
const COMPANY_ITSELF_PERSON: &str = "";

#[derive(Debug, Clone)]
struct OAuthEndpoints {
    issuer: String,
    authorize_url: String,
    token_url: String,
    userinfo_url: String,
}

fn oauth_endpoints() -> Result<OAuthEndpoints, String> {
    match std::env::var(GOOGLE_OAUTH_URL_ENV) {
        Ok(raw) if !raw.trim().is_empty() => {
            let trimmed = raw.trim().trim_end_matches('/');
            if !is_loopback_http_url(trimmed) {
                return Err("INSTRUKT_GOOGLE_OAUTH_URL must be a loopback http URL".into());
            }
            Ok(OAuthEndpoints {
                issuer: trimmed.to_owned(),
                authorize_url: format!("{trimmed}/authorize"),
                token_url: format!("{trimmed}/token"),
                userinfo_url: format!("{trimmed}/userinfo"),
            })
        }
        _ => Ok(OAuthEndpoints {
            issuer: GOOGLE_ISSUER.to_owned(),
            authorize_url: GOOGLE_AUTH_ENDPOINT.to_owned(),
            token_url: GOOGLE_TOKEN_ENDPOINT.to_owned(),
            userinfo_url: GOOGLE_USERINFO_ENDPOINT.to_owned(),
        }),
    }
}

pub(crate) fn is_loopback_http_url(raw: &str) -> bool {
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

/// Reserved internal `mcp_registrations`/`mcp_logins` server key for one company inbox.
/// Contains `:` which is invalid in `ProjectSlug`, so it can never collide with
/// or be listed by `instrukt mcp`.
pub fn inbox_server_namespace(inbox: &ProjectSlug) -> String {
    format!("inbox:{}", inbox.as_str())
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

/// Outcome of acquiring a usable access token for a company inbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccessTokenError {
    NotSignedIn,
    Revoked(String),
    Transient(String),
}

fn random_hex(bytes_len: usize) -> Result<String, String> {
    let mut buf = vec![0u8; bytes_len];
    SystemRandom::new()
        .fill(&mut buf)
        .map_err(|_| "secure random source unavailable".to_owned())?;
    Ok(hex::encode(buf))
}

fn random_urlsafe(bytes_len: usize) -> Result<String, String> {
    let mut buf = vec![0u8; bytes_len];
    SystemRandom::new()
        .fill(&mut buf)
        .map_err(|_| "secure random source unavailable".to_owned())?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buf))
}

fn resolve_client_creds(
    home: &Home,
    company: &ProjectSlug,
    inbox: &CompanyInboxConfig,
) -> Result<(String, String), String> {
    let source = SecretSource::Company(company.clone());
    let id = resolve_secret_from(home, &source, &inbox.client.id)
        .map_err(|e| format!("inbox `{}` client.id unavailable: {e}", inbox.key))?;
    let secret = resolve_secret_from(home, &source, &inbox.client.secret)
        .map_err(|e| format!("inbox `{}` client.secret unavailable: {e}", inbox.key))?;
    let id = id.trim().to_owned();
    let secret = secret.trim().to_owned();
    if id.is_empty() || secret.is_empty() {
        return Err(format!(
            "inbox `{}` OAuth client credentials are blank",
            inbox.key
        ));
    }
    Ok((id, secret))
}

fn return_address_for(ingress_url: Option<&str>, return_id: &str) -> Option<String> {
    let base = ingress_url?.trim().trim_end_matches('/');
    (!base.is_empty()).then(|| format!("{base}/hooks/inbound/sign-in/{return_id}"))
}

/// Ensures a stable registration row exists in `mcp_registrations` for
/// `(company, inbox:<key>)`, retiring any stale registration whose client ID
/// or secret digest changed.
pub fn ensure_inbox_registration(
    home: &Home,
    company: &ProjectSlug,
    inbox: &CompanyInboxConfig,
    now: Timestamp,
) -> Result<InboxClientRegistration, String> {
    let (client_id, client_secret) = resolve_client_creds(home, company, inbox)?;
    let secret_digest = hex::encode(Sha256::digest(client_secret.as_bytes()));
    let endpoints = oauth_endpoints()?;
    let global = Configuration::load_global(home)
        .map_err(|e| format!("cannot read global configuration: {e}"))?;
    let ingress_url = global
        .ingress_url()
        .map_err(|e| format!("cannot read ingress.url: {e}"))?;
    let server_ns = inbox_server_namespace(&inbox.key);
    let key = StateCredentialKey::ensure(home)
        .map_err(|e| format!("state credential key unavailable: {e}"))?;

    let mut db = StateDb::open(home).map_err(|e| format!("cannot open state database: {e}"))?;
    let tx = db
        .transaction()
        .map_err(|e| format!("failed to start registration transaction: {e}"))?;
    let existing: Option<(String, String, Option<String>, String)> = tx
        .query_row(
            "SELECT return_id, client_id, secret_digest, return_address
             FROM mcp_registrations
             WHERE company = ?1 AND server = ?2 AND declared = 1 AND retired_at IS NULL",
            params![company.as_str(), server_ns.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(|e| format!("failed to query inbox registration: {e}"))?;
    let (result_return_id, result_return_addr) = if let Some((
        ret_id,
        stored_id,
        stored_digest,
        stored_addr,
    )) = existing
    {
        let expected_addr = return_address_for(ingress_url.as_deref(), &ret_id);
        if stored_id == client_id && stored_digest.as_deref() == Some(secret_digest.as_str()) {
            if let Some(ref addr) = expected_addr
                && addr != &stored_addr
            {
                tx.execute(
                    "UPDATE mcp_registrations SET return_address = ?1 WHERE return_id = ?2",
                    params![addr, ret_id],
                )
                .map_err(|e| format!("failed to update return_address: {e}"))?;
            }
            let addr = expected_addr.or_else(|| (!stored_addr.is_empty()).then_some(stored_addr));
            tx.commit()
                .map_err(|e| format!("failed to commit inbox registration: {e}"))?;
            (ret_id, addr)
        } else {
            // Client credentials changed: retire registration and drop logins bound to it.
            tx.execute(
                "UPDATE mcp_registrations SET retired_at = ?1 WHERE return_id = ?2",
                params![now.to_string(), ret_id],
            )
            .map_err(|e| format!("failed to retire inbox registration: {e}"))?;
            tx.execute(
                "DELETE FROM mcp_logins WHERE company = ?1 AND person = ?2 AND server = ?3",
                params![company.as_str(), COMPANY_ITSELF_PERSON, server_ns.as_str()],
            )
            .map_err(|e| format!("failed to drop retired inbox login: {e}"))?;
            tx.execute(
                "UPDATE mcp_sign_ins SET state = 'cancelled', closed_at = ?1, code_verifier = NULL, nonce = NULL
                 WHERE company = ?2 AND person = ?3 AND server = ?4 AND state IN ('open', 'exchanging')",
                params![now.to_string(), company.as_str(), COMPANY_ITSELF_PERSON, server_ns.as_str()],
            )
            .map_err(|e| format!("failed to cancel retired inbox sign-ins: {e}"))?;

            let new_return_id = random_hex(16)?;
            let new_return_addr = return_address_for(ingress_url.as_deref(), &new_return_id);
            let enc_secret = key
                .encrypt(
                    CredentialAad::McpRegistrationClientSecret {
                        return_id: &new_return_id,
                    },
                    &client_secret,
                )
                .map_err(|e| format!("failed to encrypt inbox client secret: {e}"))?;
            tx.execute(
                "INSERT INTO mcp_registrations
                     (return_id, company, server, host_client, issuer, declared, client_id, client_secret, secret_digest, return_address, registered_at, signed_return)
                 VALUES (?1, ?2, ?3, NULL, ?4, 1, ?5, ?6, ?7, ?8, ?9, 0)",
                params![
                    new_return_id,
                    company.as_str(),
                    server_ns.as_str(),
                    endpoints.issuer,
                    client_id,
                    enc_secret,
                    secret_digest,
                    new_return_addr.as_deref().unwrap_or(""),
                    now.to_string()
                ],
            )
            .map_err(|e| format!("failed to insert inbox registration: {e}"))?;
            tx.commit()
                .map_err(|e| format!("failed to commit inbox registration: {e}"))?;
            (new_return_id, new_return_addr)
        }
    } else {
        let new_return_id = random_hex(16)?;
        let new_return_addr = return_address_for(ingress_url.as_deref(), &new_return_id);
        let enc_secret = key
            .encrypt(
                CredentialAad::McpRegistrationClientSecret {
                    return_id: &new_return_id,
                },
                &client_secret,
            )
            .map_err(|e| format!("failed to encrypt inbox client secret: {e}"))?;
        tx.execute(
            "INSERT INTO mcp_registrations
                 (return_id, company, server, host_client, issuer, declared, client_id, client_secret, secret_digest, return_address, registered_at, signed_return)
             VALUES (?1, ?2, ?3, NULL, ?4, 1, ?5, ?6, ?7, ?8, ?9, 0)",
            params![
                new_return_id,
                company.as_str(),
                server_ns.as_str(),
                endpoints.issuer,
                client_id,
                enc_secret,
                secret_digest,
                new_return_addr.as_deref().unwrap_or(""),
                now.to_string()
            ],
        )
        .map_err(|e| format!("failed to insert inbox registration: {e}"))?;
        tx.commit()
            .map_err(|e| format!("failed to commit inbox registration: {e}"))?;
        (new_return_id, new_return_addr)
    };

    Ok(InboxClientRegistration {
        inbox: inbox.key.to_string(),
        address: inbox.address.clone(),
        client_id,
        return_id: result_return_id,
        return_address: result_return_addr,
    })
}

/// Starts an interactive PKCE `S256` OAuth sign-in flow for the company inbox's
/// designated `address` (no personal sign-in; `login_hint` set to inbox address).
pub fn start_inbox_sign_in(
    home: &Home,
    company: &ProjectSlug,
    inbox: &CompanyInboxConfig,
    now: Timestamp,
) -> Result<InboxSignInStart, String> {
    let reg = ensure_inbox_registration(home, company, inbox, now)?;
    let Some(return_address) = reg.return_address else {
        return Err(
            "global `ingress.url` must be configured before starting company inbox sign-in".into(),
        );
    };
    let endpoints = oauth_endpoints()?;
    let state_raw = random_urlsafe(24)?;
    let state_digest = hex::encode(Sha256::digest(state_raw.as_bytes()));
    let code_verifier = random_urlsafe(32)?;
    let code_challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(Sha256::digest(code_verifier.as_bytes()));
    let expires_at = now
        .checked_add(SignedDuration::from_secs(SIGN_IN_TTL_SECS))
        .map_err(|e| format!("timestamp overflow: {e}"))?;
    let server_ns = inbox_server_namespace(&inbox.key);
    let key = StateCredentialKey::ensure(home)
        .map_err(|e| format!("state credential key unavailable: {e}"))?;
    let enc_verifier = key
        .encrypt(
            CredentialAad::McpSignInCodeVerifier {
                state_digest: &state_digest,
            },
            &code_verifier,
        )
        .map_err(|e| format!("failed to encrypt PKCE verifier: {e}"))?;

    let mut db = StateDb::open(home).map_err(|e| format!("cannot open state database: {e}"))?;
    let tx = db
        .transaction()
        .map_err(|e| format!("failed to start inbox sign-in transaction: {e}"))?;
    tx.execute(
        "UPDATE mcp_sign_ins SET state = 'cancelled', closed_at = ?1, code_verifier = NULL, nonce = NULL
         WHERE company = ?2 AND person = ?3 AND server = ?4 AND state = 'open'",
        params![now.to_string(), company.as_str(), COMPANY_ITSELF_PERSON, server_ns.as_str()],
    )
    .map_err(|e| format!("failed to cancel prior inbox sign-in: {e}"))?;
    tx.execute(
        "INSERT INTO mcp_sign_ins
             (state_digest, company, person, server, return_id, resource, scopes, generation,
              connector, conversation, message, recipient, code_verifier, nonce, created_at,
              expires_at, state, issuer_proof, issuer)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, '', '', '', ?8, ?9, NULL, ?10, ?11, 'open', 'named_return', ?12)",
        params![
            state_digest,
            company.as_str(),
            COMPANY_ITSELF_PERSON,
            server_ns.as_str(),
            reg.return_id,
            endpoints.issuer,
            GMAIL_READONLY_SCOPES,
            inbox.address,
            enc_verifier,
            now.to_string(),
            expires_at.to_string(),
            endpoints.issuer,
        ],
    )
    .map_err(|e| format!("failed to insert inbox sign-in: {e}"))?;
    tx.commit()
        .map_err(|e| format!("failed to commit inbox sign-in: {e}"))?;

    let mut url = url::Url::parse(&endpoints.authorize_url)
        .map_err(|e| format!("invalid OAuth authorize URL: {e}"))?;
    url.query_pairs_mut()
        .append_pair("client_id", &reg.client_id)
        .append_pair("redirect_uri", &return_address)
        .append_pair("response_type", "code")
        .append_pair("scope", GMAIL_READONLY_SCOPES)
        .append_pair("access_type", "offline")
        .append_pair("prompt", "consent")
        .append_pair("login_hint", &inbox.address)
        .append_pair("state", &state_raw)
        .append_pair("code_challenge", &code_challenge)
        .append_pair("code_challenge_method", "S256");

    Ok(InboxSignInStart {
        inbox: inbox.key.to_string(),
        address: inbox.address.clone(),
        authorize_url: url.into(),
        return_address,
        expires_at: expires_at.to_string(),
    })
}

/// Clears any stored login and cancels open sign-ins for `(company, inbox)`.
pub fn sign_out_inbox(
    home: &Home,
    company: &ProjectSlug,
    inbox: &ProjectSlug,
    now: Timestamp,
) -> Result<bool, String> {
    let server_ns = inbox_server_namespace(inbox);
    let mut db = StateDb::open(home).map_err(|e| format!("cannot open state database: {e}"))?;
    let tx = db
        .transaction()
        .map_err(|e| format!("failed to start inbox sign-out transaction: {e}"))?;
    let deleted = tx
        .execute(
            "DELETE FROM mcp_logins WHERE company = ?1 AND person = ?2 AND server = ?3",
            params![company.as_str(), COMPANY_ITSELF_PERSON, server_ns.as_str()],
        )
        .map_err(|e| format!("failed to delete inbox login: {e}"))?;
    let cancelled = tx
        .execute(
            "UPDATE mcp_sign_ins SET state = 'cancelled', closed_at = ?1, code_verifier = NULL, nonce = NULL
             WHERE company = ?2 AND person = ?3 AND server = ?4 AND state IN ('open', 'exchanging')",
            params![now.to_string(), company.as_str(), COMPANY_ITSELF_PERSON, server_ns.as_str()],
        )
        .map_err(|e| format!("failed to cancel inbox sign-ins: {e}"))?;
    tx.commit()
        .map_err(|e| format!("failed to commit inbox sign-out: {e}"))?;
    Ok(deleted > 0 || cancelled > 0)
}

/// Completes any pending sign-in return sitting in the cluster `SignInStore`
/// for `(company, inbox)` by exchanging the authorization code, verifying the
/// signed-in account email matches `inbox.address` (case-insensitively), and
/// persisting encrypted access & refresh tokens in `mcp_logins`.
pub fn complete_pending_inbox_sign_in(
    home: &Home,
    company: &ProjectSlug,
    inbox: &CompanyInboxConfig,
    meter: &CallMeter,
    now: Timestamp,
) -> Result<bool, String> {
    let server_ns = inbox_server_namespace(&inbox.key);
    let Some(read) = StateRead::open(home).map_err(|e| format!("state read failed: {e}"))? else {
        return Ok(false);
    };
    let pending: Option<(String, String, String, String)> = read
        .conn()
        .query_row(
            "SELECT state_digest, return_id, code_verifier, expires_at
             FROM mcp_sign_ins
             WHERE company = ?1 AND person = ?2 AND server = ?3 AND state = 'open'
             ORDER BY created_at DESC LIMIT 1",
            params![company.as_str(), COMPANY_ITSELF_PERSON, server_ns.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(|e| format!("failed to query open inbox sign-in: {e}"))?;
    drop(read);
    let Some((state_digest, return_id, enc_verifier, expires_at_str)) = pending else {
        return Ok(false);
    };
    if expires_at_str
        .parse::<Timestamp>()
        .is_ok_and(|exp| exp <= now)
    {
        if let Ok(mut db) = StateDb::open(home)
            && let Ok(tx) = db.transaction()
        {
            let _ = tx.execute(
                "UPDATE mcp_sign_ins SET state = 'expired', closed_at = ?1, code_verifier = NULL WHERE state_digest = ?2",
                params![now.to_string(), state_digest],
            );
            let _ = tx.commit();
        }
        return Ok(false);
    }

    let global =
        Configuration::load_global(home).map_err(|e| format!("cannot read global config: {e}"))?;
    let Ok(store) = SignInStore::open(&global) else {
        return Ok(false);
    };
    let Ok(Some(entry)) = store.claim(&state_digest) else {
        return Ok(false);
    };
    if entry.return_id != return_id {
        return Err("sign-in return_id mismatch".into());
    }
    let Some(code) = entry.code.as_deref() else {
        if let Ok(mut db) = StateDb::open(home)
            && let Ok(tx) = db.transaction()
        {
            let _ = tx.execute(
                "UPDATE mcp_sign_ins SET state = 'declined', closed_at = ?1, code_verifier = NULL, failure = 'provider returned OAuth error' WHERE state_digest = ?2",
                params![now.to_string(), state_digest],
            );
            let _ = tx.commit();
        }
        return Ok(false);
    };

    let key = StateCredentialKey::load(home)
        .map_err(|e| format!("state credential key unavailable: {e}"))?;
    let code_verifier = key
        .decrypt(
            CredentialAad::McpSignInCodeVerifier {
                state_digest: &state_digest,
            },
            &enc_verifier,
        )
        .map_err(|e| format!("cannot decrypt PKCE verifier: {e}"))?;
    let reg = ensure_inbox_registration(home, company, inbox, now)?;
    let Some(return_address) = reg.return_address else {
        return Err("ingress.url is required to exchange inbox authorization code".into());
    };
    let (client_id, client_secret) = resolve_client_creds(home, company, inbox)?;
    let endpoints = oauth_endpoints()?;

    let token_resp = exchange_code(
        &endpoints,
        &client_id,
        &client_secret,
        &return_address,
        code,
        &code_verifier,
        meter,
    )?;
    let verified_email = fetch_userinfo_email(&endpoints, &token_resp.access_token, meter)?;
    if !verified_email.eq_ignore_ascii_case(&inbox.address) {
        if let Ok(mut db) = StateDb::open(home)
            && let Ok(tx) = db.transaction()
        {
            let _ = tx.execute(
                "UPDATE mcp_sign_ins SET state = 'refused', closed_at = ?1, code_verifier = NULL,
                 failure = 'signed-in account does not match configured company inbox address'
                 WHERE state_digest = ?2",
                params![now.to_string(), state_digest],
            );
            let _ = tx.commit();
        }
        return Err(
            "inbox sign-in refused: authenticated account does not match configured company inbox address"
                .into(),
        );
    }

    let expires_at = token_resp.expires_in.and_then(|secs| {
        now.checked_add(SignedDuration::from_secs(secs.clamp(1, 365 * 86400)))
            .ok()
            .map(|t| t.to_string())
    });
    let enc_access = key
        .encrypt(
            CredentialAad::McpLoginAccessToken {
                company: company.as_str(),
                person: COMPANY_ITSELF_PERSON,
                server: &server_ns,
            },
            &token_resp.access_token,
        )
        .map_err(|e| format!("failed to encrypt access token: {e}"))?;
    let enc_refresh = token_resp
        .refresh_token
        .as_deref()
        .map(|rt| {
            key.encrypt(
                CredentialAad::McpLoginRefreshToken {
                    company: company.as_str(),
                    person: COMPANY_ITSELF_PERSON,
                    server: &server_ns,
                },
                rt,
            )
        })
        .transpose()
        .map_err(|e| format!("failed to encrypt refresh token: {e}"))?;

    let mut db = StateDb::open(home).map_err(|e| format!("state db failed: {e}"))?;
    let tx = db
        .transaction()
        .map_err(|e| format!("failed to start inbox login transaction: {e}"))?;
    tx.execute(
        "INSERT INTO mcp_logins
             (company, person, server, resource, subject, return_id, access_token,
              expires_at, checked, refresh_token, scopes, signed_in_at, renewed_at, account)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, ?9, ?10, ?11, NULL, ?12)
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
             account = excluded.account",
        params![
            company.as_str(),
            COMPANY_ITSELF_PERSON,
            server_ns.as_str(),
            endpoints.issuer,
            verified_email.to_lowercase(),
            reg.return_id,
            enc_access,
            expires_at,
            enc_refresh,
            GMAIL_READONLY_SCOPES,
            now.to_string(),
            inbox.address,
        ],
    )
    .map_err(|e| format!("failed to store inbox login: {e}"))?;
    tx.execute(
        "UPDATE mcp_sign_ins SET state = 'completed', closed_at = ?1, code_verifier = NULL, account = ?2
         WHERE state_digest = ?3",
        params![now.to_string(), inbox.address, state_digest],
    )
    .map_err(|e| format!("failed to close inbox sign-in: {e}"))?;
    tx.commit()
        .map_err(|e| format!("failed to commit inbox login: {e}"))?;
    let _ = StoreOutcome::Stored;
    Ok(true)
}

/// Returns the non-secret login status for `(company, inbox)`.
pub fn inbox_login_state(
    home: &Home,
    company: &ProjectSlug,
    inbox: &ProjectSlug,
    now: Timestamp,
) -> Result<InboxLoginState, String> {
    let server_ns = inbox_server_namespace(inbox);
    let Some(read) = StateRead::open(home).map_err(|e| format!("state read failed: {e}"))? else {
        return Ok(InboxLoginState::Needed);
    };
    let login: Option<(Option<String>, Option<String>)> = read
        .conn()
        .query_row(
            "SELECT account, expires_at FROM mcp_logins WHERE company = ?1 AND person = ?2 AND server = ?3",
            params![company.as_str(), COMPANY_ITSELF_PERSON, server_ns.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| format!("failed reading inbox login state: {e}"))?;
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
             WHERE company = ?1 AND person = ?2 AND server = ?3 AND state = 'open'
             ORDER BY created_at DESC LIMIT 1",
            params![company.as_str(), COMPANY_ITSELF_PERSON, server_ns.as_str()],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| format!("failed reading inbox pending sign-in: {e}"))?;
    if let Some(exp) = open
        && exp.parse::<Timestamp>().is_ok_and(|ts| ts > now)
    {
        return Ok(InboxLoginState::Pending { expires_at: exp });
    }
    Ok(InboxLoginState::Needed)
}

/// Acquires a valid bearer access token for `(company, inbox)`, completing any
/// pending sign-in return and automatically refreshing via stored refresh token
/// when nearing expiry or after a 401 rejection.
pub fn valid_access_token(
    home: &Home,
    company: &ProjectSlug,
    inbox: &CompanyInboxConfig,
    meter: &CallMeter,
    now: Timestamp,
    force_refresh: bool,
) -> Result<String, AccessTokenError> {
    let _ = complete_pending_inbox_sign_in(home, company, inbox, meter, now);
    let server_ns = inbox_server_namespace(&inbox.key);
    let read = StateRead::open(home)
        .map_err(|e| AccessTokenError::Transient(format!("state read failed: {e}")))?
        .ok_or(AccessTokenError::NotSignedIn)?;
    struct StoredInboxLogin {
        access_token: String,
        expires_at: Option<String>,
        refresh_token: Option<String>,
        account: Option<String>,
    }
    let row: Option<StoredInboxLogin> = read
        .conn()
        .query_row(
            "SELECT access_token, expires_at, refresh_token, account
             FROM mcp_logins
             WHERE company = ?1 AND person = ?2 AND server = ?3",
            params![company.as_str(), COMPANY_ITSELF_PERSON, server_ns.as_str()],
            |r| {
                Ok(StoredInboxLogin {
                    access_token: r.get(0)?,
                    expires_at: r.get(1)?,
                    refresh_token: r.get(2)?,
                    account: r.get(3)?,
                })
            },
        )
        .optional()
        .map_err(|e| AccessTokenError::Transient(format!("inbox login query failed: {e}")))?;
    drop(read);
    let Some(StoredInboxLogin {
        access_token: enc_access,
        expires_at: expires_at_str,
        refresh_token: enc_refresh,
        account,
    }) = row
    else {
        return Err(AccessTokenError::NotSignedIn);
    };
    if let Some(acct) = account.as_deref()
        && !acct.eq_ignore_ascii_case(&inbox.address)
    {
        return Err(AccessTokenError::Revoked(
            "stored inbox login account does not match configured address".into(),
        ));
    }
    let key = StateCredentialKey::load(home).map_err(|e| {
        AccessTokenError::Transient(format!("state credential key unavailable: {e}"))
    })?;
    let access_token = key
        .decrypt(
            CredentialAad::McpLoginAccessToken {
                company: company.as_str(),
                person: COMPANY_ITSELF_PERSON,
                server: &server_ns,
            },
            &enc_access,
        )
        .map_err(|e| {
            AccessTokenError::Revoked(format!("cannot decrypt inbox access token: {e}"))
        })?;

    let needs_refresh = force_refresh
        || expires_at_str
            .as_deref()
            .and_then(|s| s.parse::<Timestamp>().ok())
            .is_some_and(|exp| {
                exp <= now
                    .checked_add(SignedDuration::from_secs(REFRESH_LEAD_SECS))
                    .unwrap_or(now)
            });

    if !needs_refresh {
        return Ok(access_token);
    }

    let Some(enc_refresh) = enc_refresh else {
        return Err(AccessTokenError::Revoked(
            "inbox access token expired and no refresh token is stored".into(),
        ));
    };
    let refresh_token = key
        .decrypt(
            CredentialAad::McpLoginRefreshToken {
                company: company.as_str(),
                person: COMPANY_ITSELF_PERSON,
                server: &server_ns,
            },
            &enc_refresh,
        )
        .map_err(|e| AccessTokenError::Revoked(format!("cannot decrypt refresh token: {e}")))?;
    let (client_id, client_secret) =
        resolve_client_creds(home, company, inbox).map_err(AccessTokenError::Transient)?;
    let endpoints = oauth_endpoints().map_err(AccessTokenError::Transient)?;

    let refreshed = refresh_access_token(
        &endpoints,
        &client_id,
        &client_secret,
        &refresh_token,
        meter,
    )?;
    let new_expires = refreshed.expires_in.and_then(|secs| {
        now.checked_add(SignedDuration::from_secs(secs.clamp(1, 365 * 86400)))
            .ok()
            .map(|t| t.to_string())
    });
    let new_enc_access = key
        .encrypt(
            CredentialAad::McpLoginAccessToken {
                company: company.as_str(),
                person: COMPANY_ITSELF_PERSON,
                server: &server_ns,
            },
            &refreshed.access_token,
        )
        .map_err(|e| {
            AccessTokenError::Transient(format!("failed encrypting renewed token: {e}"))
        })?;
    let new_enc_refresh = refreshed
        .refresh_token
        .as_deref()
        .map(|rt| {
            key.encrypt(
                CredentialAad::McpLoginRefreshToken {
                    company: company.as_str(),
                    person: COMPANY_ITSELF_PERSON,
                    server: &server_ns,
                },
                rt,
            )
        })
        .transpose()
        .map_err(|e| {
            AccessTokenError::Transient(format!("failed encrypting rotated refresh token: {e}"))
        })?;

    let mut db = StateDb::open(home)
        .map_err(|e| AccessTokenError::Transient(format!("cannot open state db: {e}")))?;
    let tx = db
        .transaction()
        .map_err(|e| AccessTokenError::Transient(format!("cannot start refresh tx: {e}")))?;
    tx.execute(
        "UPDATE mcp_logins
         SET access_token = ?1,
             expires_at = ?2,
             refresh_token = COALESCE(?3, refresh_token),
             renewed_at = ?4
         WHERE company = ?5 AND person = ?6 AND server = ?7",
        params![
            new_enc_access,
            new_expires,
            new_enc_refresh,
            now.to_string(),
            company.as_str(),
            COMPANY_ITSELF_PERSON,
            server_ns.as_str(),
        ],
    )
    .map_err(|e| AccessTokenError::Transient(format!("failed saving renewed inbox token: {e}")))?;
    tx.commit().map_err(|e| {
        AccessTokenError::Transient(format!("failed committing renewed inbox token: {e}"))
    })?;

    Ok(refreshed.access_token)
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_in: Option<i64>,
}

#[derive(Deserialize)]
struct TokenErrorBody {
    #[serde(default)]
    error: Option<String>,
}

#[derive(Deserialize)]
struct UserInfoResponse {
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    email_verified: Option<bool>,
}

fn exchange_code(
    endpoints: &OAuthEndpoints,
    client_id: &str,
    client_secret: &str,
    redirect_uri: &str,
    code: &str,
    code_verifier: &str,
    meter: &CallMeter,
) -> Result<TokenResponse, String> {
    let client = build_direct_single_send_client(&ClientConfig {
        connect_timeout: Duration::from_secs(10),
        request_timeout: Duration::from_secs(20),
        follow_redirects: false,
        ..ClientConfig::default()
    })
    .map_err(|_| "failed building OAuth token HTTP client".to_owned())?;
    let form = [
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", redirect_uri),
        ("client_id", client_id),
        ("client_secret", client_secret),
        ("code_verifier", code_verifier),
    ];
    let call_key = CallKey::new(
        "google-oauth",
        instrukt_outside::http::origin_scope(&endpoints.token_url),
        "mail_inbox.oauth.exchange",
    );
    let bytes = instrukt_outside::runtime::block_on(async {
        let resp = send_metered(
            client.post(&endpoints.token_url).form(&form),
            meter,
            &call_key,
            ChargeRule::AllCharged,
        )
        .await
        .map_err(|_| "OAuth token endpoint unreachable".to_owned())?;
        let status = resp.status();
        let body = read_bounded_body(resp, 64 * 1024)
            .await
            .map_err(|_| "OAuth token response exceeded size limit".to_owned())?;
        if !status.is_success() {
            let code_label = serde_json::from_slice::<TokenErrorBody>(&body)
                .ok()
                .and_then(|e| e.error)
                .unwrap_or_else(|| format!("http_{}", status.as_u16()));
            return Err(format!("OAuth code exchange failed ({code_label})"));
        }
        Ok(body)
    })
    .map_err(|_| "async runtime unavailable for OAuth token exchange".to_owned())??;
    serde_json::from_slice::<TokenResponse>(&bytes)
        .map_err(|_| "OAuth token response was invalid JSON".to_owned())
}

fn refresh_access_token(
    endpoints: &OAuthEndpoints,
    client_id: &str,
    client_secret: &str,
    refresh_token: &str,
    meter: &CallMeter,
) -> Result<TokenResponse, AccessTokenError> {
    let client = build_direct_single_send_client(&ClientConfig {
        connect_timeout: Duration::from_secs(10),
        request_timeout: Duration::from_secs(20),
        follow_redirects: false,
        ..ClientConfig::default()
    })
    .map_err(|_| AccessTokenError::Transient("failed building OAuth refresh HTTP client".into()))?;
    let form = [
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("client_id", client_id),
        ("client_secret", client_secret),
    ];
    let call_key = CallKey::new(
        "google-oauth",
        instrukt_outside::http::origin_scope(&endpoints.token_url),
        "mail_inbox.oauth.refresh",
    );
    let bytes = instrukt_outside::runtime::block_on(async {
        let resp = send_metered(
            client.post(&endpoints.token_url).form(&form),
            meter,
            &call_key,
            ChargeRule::AllCharged,
        )
        .await
        .map_err(|_| AccessTokenError::Transient("OAuth token endpoint unreachable".into()))?;
        let status = resp.status();
        let body = read_bounded_body(resp, 64 * 1024).await.map_err(|_| {
            AccessTokenError::Transient("OAuth refresh response exceeded limit".into())
        })?;
        if !status.is_success() {
            let err_code = serde_json::from_slice::<TokenErrorBody>(&body)
                .ok()
                .and_then(|e| e.error)
                .unwrap_or_default();
            if status.as_u16() == 400 || status.as_u16() == 401 || err_code == "invalid_grant" {
                return Err(AccessTokenError::Revoked(format!(
                    "OAuth refresh rejected ({})",
                    if err_code.is_empty() {
                        "unauthorized"
                    } else {
                        &err_code
                    }
                )));
            }
            return Err(AccessTokenError::Transient(format!(
                "OAuth refresh failed with HTTP {}",
                status.as_u16()
            )));
        }
        Ok(body)
    })
    .map_err(|_| AccessTokenError::Transient("async runtime unavailable".into()))??;
    serde_json::from_slice::<TokenResponse>(&bytes)
        .map_err(|_| AccessTokenError::Transient("invalid OAuth refresh response JSON".into()))
}

fn fetch_userinfo_email(
    endpoints: &OAuthEndpoints,
    access_token: &str,
    meter: &CallMeter,
) -> Result<String, String> {
    let client = build_direct_single_send_client(&ClientConfig {
        connect_timeout: Duration::from_secs(10),
        request_timeout: Duration::from_secs(15),
        follow_redirects: false,
        ..ClientConfig::default()
    })
    .map_err(|_| "failed building userinfo HTTP client".to_owned())?;
    let call_key = CallKey::new(
        "google-oauth",
        instrukt_outside::http::origin_scope(&endpoints.userinfo_url),
        "mail_inbox.oauth.userinfo",
    );
    let bytes = instrukt_outside::runtime::block_on(async {
        let resp = send_metered(
            client
                .get(&endpoints.userinfo_url)
                .bearer_auth(access_token),
            meter,
            &call_key,
            ChargeRule::AllCharged,
        )
        .await
        .map_err(|_| "userinfo endpoint unreachable".to_owned())?;
        if !resp.status().is_success() {
            return Err(format!(
                "userinfo endpoint returned HTTP {}",
                resp.status().as_u16()
            ));
        }
        read_bounded_body(resp, 32 * 1024)
            .await
            .map_err(|_| "userinfo response exceeded size limit".to_owned())
    })
    .map_err(|_| "async runtime unavailable".to_owned())??;
    let info: UserInfoResponse =
        serde_json::from_slice(&bytes).map_err(|_| "invalid userinfo JSON".to_owned())?;
    if info.email_verified == Some(false) {
        return Err("Google account email is not verified".into());
    }
    info.email
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "userinfo response omitted email".to_owned())
}
