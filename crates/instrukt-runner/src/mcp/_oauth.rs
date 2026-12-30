//! OAuth 2.1 authorization-code sign-in (`speaker_login: sign-in`),
//! local-boundary ingress reachability check (`instrukt mcp check-ingress`),
//! and `instrukt mcp sign-out`.
//!
//! OAuth PKCE authorization URL construction, authorization-code token
//! exchange, RFC 9207 `iss` verification, and refresh-token renewal delegate
//! to `rmcp::transport::auth::AuthorizationManager`.

mod _company;

use std::path::Path;
use std::time::{Duration, Instant};

use instrukt_core::config::{
    Configuration, LayerKind, McpServer, SecretSource, SignInIdentity, resolve_secret_from,
};
use instrukt_core::digest::sha256_hex;
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::state_db::rusqlite::{Connection, OptionalExtension, params};
use instrukt_core::state_db::{
    CredentialAad, STATE_KEY_SECRET, StateCredentialKey, StateDb, StateDbError, StateRead,
};
use jiff::Timestamp;
use rmcp::transport::auth::{
    AuthError, CredentialStore, InMemoryCredentialStore, InMemoryStateStore, OAuthClientConfig,
    OAuthTokenResponse, StateStore, StoredAuthorizationState, StoredCredentials,
};
use serde::Serialize;
use serde_json::{Value, json};

use super::_discover::{self, DiscoveredAuth, discover_auth};
use super::_http;
use super::_id_token;
use super::_issuer_proof::{
    self, ClaimedReturnAction, IssuerProofKind, IssuerProofPin, NewSignInRow, PendingSignIn,
    PreRegistrationPlan,
};
use super::_registrations::{
    DynamicRegistrationRequest, Registration, canonical_dcr_scopes,
    ensure_company_client_registration, ensure_dynamic_registration,
    ensure_host_client_registration, query_active_dynamic_registration_scopes,
    random_base64url_256, random_hex_128,
};
use super::_sign_in_store::{SignInReturnEntry, SignInStore};
use super::_tokens::{bearer_logins, cached_login_usable, is_token_fresh};
use super::{CallLogin, Consent, Login, McpError, ReadyLogin, Scrub, Speaker};
pub use _company::{CompanyLoginState, CompanyLoginStatus, UnfinishedSignIn};
pub(super) use _company::{
    company_login_status, request_company_sign_in_attention, sign_in_command,
};

pub(super) const SIGN_IN_WAIT_SECS: u64 = 90;
pub(super) const COMPANY_SIGN_IN_LIFETIME_SECS: i64 = 86_400;
const OPERATOR_SIGN_IN_LIFETIME_SECS: i64 = 600;
/// The key's person for a login that belongs to the company itself.
pub(super) const COMPANY_ITSELF: &str = "";
/// How long an open link is waited on before a call replaces it with a fresh one.
const FRESH_LINK_AFTER_SECS: i64 = 600;
/// How long a claimed return may take to exchange before a new sign-in may start.
pub(super) const EXCHANGE_LIFETIME_SECS: i64 = 600;
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// Result of `instrukt mcp check-ingress [--json]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IngressCheckReport {
    pub ok: bool,
    pub ingress_url: String,
    pub cluster_reachable: bool,
    pub callback_verified: bool,
}

pub(super) struct RawStoredLogin {
    pub(super) resource: String,
    pub(super) subject: Option<String>,
    pub(super) return_id: String,
    pub(super) raw_access_token: String,
    pub(super) expires_at: Option<String>,
    pub(super) checked: i32,
    pub(super) raw_refresh_token: Option<String>,
    pub(super) renewing_until: Option<String>,
    pub(super) account: Option<String>,
}

pub(super) struct StoredLogin {
    pub(super) resource: String,
    pub(super) subject: Option<String>,
    /// The address this login was accepted for, where one is on record.
    pub(super) account: Option<String>,
    pub(super) return_id: String,
    pub(super) access_token: String,
    pub(super) raw_access_token: String,
    pub(super) expires_at: Option<String>,
    pub(super) checked: i32,
    pub(super) refresh_token: Option<String>,
    pub(super) raw_refresh_token: Option<String>,
    pub(super) renewing_until: Option<String>,
}

/// The database key and both token contexts must identify the same login.
#[derive(Clone, Copy)]
pub(super) struct LoginKey<'a> {
    pub(super) company: &'a str,
    pub(super) person: &'a str,
    pub(super) server: &'a str,
}

impl<'a> LoginKey<'a> {
    pub(super) fn new(company: &'a ProjectSlug, person: &'a str, server: &'a str) -> Self {
        Self {
            company: company.as_str(),
            person,
            server,
        }
    }

    fn access_aad(self) -> CredentialAad<'a> {
        CredentialAad::McpLoginAccessToken {
            company: self.company,
            person: self.person,
            server: self.server,
        }
    }

    fn refresh_aad(self) -> CredentialAad<'a> {
        CredentialAad::McpLoginRefreshToken {
            company: self.company,
            person: self.person,
            server: self.server,
        }
    }

    pub(super) fn current_generation(
        self,
        conn: &Connection,
        path: &Path,
    ) -> Result<i64, StateDbError> {
        Ok(conn
            .query_row(
                "SELECT generation FROM mcp_generations WHERE company = ?1 AND person = ?2 AND server = ?3",
                params![self.company, self.person, self.server],
                |r| r.get(0),
            )
            .optional()
            .map_err(StateDbError::sqlite(path))?
            .unwrap_or(0))
    }

    pub(super) fn query_raw_login(
        self,
        conn: &Connection,
        path: &Path,
    ) -> Result<Option<RawStoredLogin>, StateDbError> {
        conn.query_row(
            "SELECT resource, subject, return_id, access_token, expires_at, checked, refresh_token, renewing_until,
                    COALESCE(account, NULLIF(person, ''))
             FROM mcp_logins
             WHERE company = ?1 AND person = ?2 AND server = ?3",
            params![self.company, self.person, self.server],
            |r| {
                Ok(RawStoredLogin {
                    resource: r.get(0)?,
                    subject: r.get(1)?,
                    return_id: r.get(2)?,
                    raw_access_token: r.get(3)?,
                    expires_at: r.get(4)?,
                    checked: r.get(5)?,
                    raw_refresh_token: r.get(6)?,
                    renewing_until: r.get(7)?,
                    account: r.get(8)?,
                })
            },
        )
        .optional()
        .map_err(StateDbError::sqlite(path))
    }

    pub(super) fn decrypt_login(
        self,
        raw: RawStoredLogin,
        key: &StateCredentialKey,
    ) -> Result<StoredLogin, StateDbError> {
        let access_token = key.decrypt(self.access_aad(), &raw.raw_access_token)?;
        let refresh_token = raw
            .raw_refresh_token
            .as_deref()
            .map(|stored| key.decrypt(self.refresh_aad(), stored))
            .transpose()?;
        Ok(StoredLogin {
            resource: raw.resource,
            subject: raw.subject,
            account: raw.account,
            return_id: raw.return_id,
            access_token,
            raw_access_token: raw.raw_access_token,
            expires_at: raw.expires_at,
            checked: raw.checked,
            refresh_token,
            raw_refresh_token: raw.raw_refresh_token,
            renewing_until: raw.renewing_until,
        })
    }

    pub(super) fn encrypt_login_tokens(
        self,
        key: &StateCredentialKey,
        access_token: &str,
        refresh_token: Option<&str>,
    ) -> Result<(String, Option<String>), StateDbError> {
        let enc_access = key.encrypt(self.access_aad(), access_token)?;
        let enc_refresh = refresh_token
            .map(|rt| key.encrypt(self.refresh_aad(), rt))
            .transpose()?;
        Ok((enc_access, enc_refresh))
    }
}

/// Verify local `ingress.url`, local cluster NATS endpoint reachability, and one real
/// external GET probe through `<ingress.url>/hooks/inbound/sign-in/<probe_return_id>`.
pub fn check_ingress(home: &Home) -> Result<IngressCheckReport, McpError> {
    let global = Configuration::load_global(home)?;
    let ingress_url = global.ingress_url()?.ok_or_else(|| McpError::Server {
        server: "ingress".into(),
        cause: "global `ingress.url` is not configured locally; set it with `instrukt config patch --global`".into(),
    })?;

    let store = SignInStore::open(&global).map_err(|error| McpError::Server {
        server: "ingress".into(),
        cause: format!("the cluster NATS endpoint is not reachable locally: {error}"),
    })?;

    let probe_return_id = random_hex_128()?;
    let probe_state = random_base64url_256()?;
    let state_digest = sha256_hex(probe_state.as_bytes());
    let probe_url = format!(
        "{}/hooks/inbound/sign-in/{probe_return_id}?state={}&code=probe",
        ingress_url.trim_end_matches('/'),
        form_urlencoded::byte_serialize(probe_state.as_bytes()).collect::<String>()
    );

    let http_client = _http::client("ingress", PROBE_TIMEOUT, PROBE_TIMEOUT, false)?;
    let safe_ingress = _http::redact_url(&ingress_url);
    let status =
        _http::run_async("ingress", async {
            let response = http_client.get(&probe_url).send().await.map_err(|error| {
                McpError::Unreachable {
                    server: "ingress".into(),
                    url: safe_ingress.clone(),
                    cause: format!(
                        "external callback probe to {safe_ingress} failed: {}",
                        error.without_url()
                    ),
                }
            })?;
            Ok::<_, McpError>(response.status().as_u16())
        })??;
    if status != 200 {
        if let Err(error) = store.claim(&state_digest) {
            tracing::warn!(event = "ingress_probe_unclaimed", %error);
        }
        return Err(McpError::Server {
            server: "ingress".into(),
            cause: format!(
                "external callback probe to {}/hooks/inbound/sign-in/... returned HTTP {status} (expected 200)",
                safe_ingress.trim_end_matches('/')
            ),
        });
    }

    match store.claim(&state_digest).map_err(|error| McpError::Server {
        server: "ingress".into(),
        cause: format!("failed to claim probe return from the cluster NATS endpoint: {error}"),
    })? {
        Some(entry)
            if entry.return_id == probe_return_id && entry.code.as_deref() == Some("probe") =>
        {
            Ok(IngressCheckReport {
                ok: true,
                ingress_url,
                cluster_reachable: true,
                callback_verified: true,
            })
        }
        Some(_) => Err(McpError::Server {
            server: "ingress".into(),
            cause: "probe return claimed from the cluster NATS endpoint did not match the sent probe".into(),
        }),
        None => Err(McpError::Server {
            server: "ingress".into(),
            cause: "external callback probe returned HTTP 200, but no matching entry arrived on the cluster NATS endpoint".into(),
        }),
    }
}

/// A machine login is always removed by name. Bulk removal belongs to a company speaker.
pub enum SignOut<'a> {
    Operator(&'a ProjectSlug),
    Speaker {
        company: &'a ProjectSlug,
        email: &'a str,
        server: Option<&'a ProjectSlug>,
    },
    /// The company's own login, whoever signed in for it.
    CompanyItself {
        company: &'a ProjectSlug,
        server: Option<&'a ProjectSlug>,
    },
}

/// What a sign-out removed on this computer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SignedOut {
    /// Servers whose authorization server was not asked to end the access,
    /// because that could have ended another login kept here.
    pub access_kept_at_provider: Vec<String>,
}

/// Cancel local access first, then attempt revocation outside the writer.
pub fn sign_out(
    home: &Home,
    target: SignOut<'_>,
    now: Timestamp,
    meter: Option<&instrukt_outside::CallMeter>,
) -> Result<SignedOut, McpError> {
    let (company, person, server) = match target {
        SignOut::Operator(name) => (None, String::new(), Some(name)),
        SignOut::Speaker {
            company,
            email,
            server,
        } => {
            let person = email.trim().to_lowercase();
            if person.is_empty() {
                return Err(McpError::Server {
                    server: company.to_string(),
                    cause: "an email address is required to sign out".into(),
                });
            }
            (Some(company), person, server)
        }
        SignOut::CompanyItself { company, server } => {
            (Some(company), COMPANY_ITSELF.to_owned(), server)
        }
    };
    let owner = match company {
        Some(company) => (company.as_str(), person.as_str()),
        None => OPERATOR,
    };
    let to_revoke = {
        let mut db = StateDb::open(home)?;
        let path = db.path().to_path_buf();
        db.write::<_, StateDbError>(|tx| {
            let servers: Vec<String> = match server {
                Some(name) => vec![name.to_string()],
                None => {
                    let mut set = std::collections::BTreeSet::new();
                    for sql in [
                        "SELECT server FROM mcp_logins WHERE company = ?1 AND person = ?2 AND server NOT LIKE 'inbox:%'",
                        "SELECT server FROM mcp_sign_ins WHERE company = ?1 AND person = ?2 AND state IN ('open', 'exchanging') AND server NOT LIKE 'inbox:%'",
                    ] {
                        let mut stmt = tx.prepare(sql).map_err(StateDbError::sqlite(&path))?;
                        let rows = stmt
                            .query_map(params![owner.0, owner.1], |r| r.get::<_, String>(0))
                            .map_err(StateDbError::sqlite(&path))?;
                        for row in rows {
                            set.insert(row.map_err(StateDbError::sqlite(&path))?);
                        }
                    }
                    set.into_iter().collect()
                }
            };

            let mut revoke_list: Vec<(String, RawStoredLogin)> = Vec::new();
            for srv in &servers {
                let login_key = LoginKey { company: owner.0, person: owner.1, server: srv };
                if let Some(login) = login_key.query_raw_login(tx, &path)? {
                    revoke_list.push((srv.clone(), login));
                }
                login_key.clear(tx, &path, now)?;
            }
            Ok(revoke_list)
        })
        .map_err(McpError::State)?
    };

    let mut signed_out = SignedOut::default();
    if !to_revoke.is_empty() {
        match StateCredentialKey::load(home) {
            Ok(key) => {
                for (server_name, raw_item) in to_revoke {
                    let login_key = LoginKey {
                        company: owner.0,
                        person: owner.1,
                        server: &server_name,
                    };
                    match login_key.decrypt_login(raw_item, &key) {
                        Ok(item) => {
                            let ending = best_effort_revoke_token(RevokeTokenRequest {
                                home,
                                company,
                                login_key,
                                caller: "mcp.sign-out",
                                login: &item,
                                meter,
                            });
                            if ending == Ending::KeptForAnother {
                                signed_out.access_kept_at_provider.push(server_name.clone());
                            }
                        }
                        Err(error) => {
                            tracing::warn!(
                                event = "mcp_sign_out_revocation_skipped",
                                company = owner.0,
                                server = %server_name,
                                reason = %error,
                                "skipping best-effort OAuth revocation for undecryptable login"
                            );
                        }
                    }
                }
            }
            Err(error) => {
                tracing::warn!(
                    event = "mcp_sign_out_revocation_skipped",
                    company = owner.0,
                    reason = %error,
                    "skipping best-effort OAuth revocation because INSTRUKT_STATE_KEY could not be loaded"
                );
            }
        }
    }
    Ok(signed_out)
}

struct RevokeTokenRequest<'a> {
    home: &'a Home,
    company: Option<&'a ProjectSlug>,
    login_key: LoginKey<'a>,
    caller: &'a str,
    login: &'a StoredLogin,
    meter: Option<&'a instrukt_outside::CallMeter>,
}

/// Whether the authorization server was left out of the end of a grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ending {
    /// Asked where it could be; a revocation request is best effort.
    BestEffort,
    /// Not asked: another login kept here could have ended with it.
    KeptForAnother,
}

fn best_effort_revoke_token(req: RevokeTokenRequest<'_>) -> Ending {
    let RevokeTokenRequest {
        home,
        company,
        login_key,
        caller,
        login,
        meter,
    } = req;
    let server_name = login_key.server;
    let return_id = login.return_id.as_str();
    let inspection = home.clone();
    let Ok(Some(read)) = StateRead::open(&inspection) else {
        return Ending::BestEffort;
    };
    struct RevokeReg {
        host_client: Option<String>,
        server: Option<String>,
        issuer: String,
        client_id: String,
        dcr_secret: Option<String>,
        secret_digest: Option<String>,
    }
    let reg_row = read
        .conn()
        .query_row(
            "SELECT host_client, server, issuer, client_id, client_secret, secret_digest
             FROM mcp_registrations WHERE return_id = ?1",
            [return_id],
            |r| {
                Ok(RevokeReg {
                    host_client: r.get(0)?,
                    server: r.get(1)?,
                    issuer: r.get(2)?,
                    client_id: r.get(3)?,
                    dcr_secret: r.get(4)?,
                    secret_digest: r.get(5)?,
                })
            },
        )
        .optional()
        .ok()
        .flatten();
    drop(read);
    let Some(RevokeReg {
        host_client,
        server: reg_server,
        issuer: pinned_issuer,
        client_id,
        dcr_secret,
        secret_digest,
    }) = reg_row
    else {
        return Ending::BestEffort;
    };
    if login_key.shares_grant(home, &pinned_issuer, login.account.as_deref()) {
        return Ending::KeptForAnother;
    }
    let Ok(auth) = discover_auth(&login.resource, server_name, caller, meter) else {
        return Ending::BestEffort;
    };
    if !pinned_issuer.is_empty() && auth.issuer != pinned_issuer {
        return Ending::BestEffort;
    }

    let client_secret = if let Some(ref host_name) = host_client {
        let Ok(slug) = ProjectSlug::parse(host_name) else {
            return Ending::BestEffort;
        };
        let Ok(clients) = Configuration::load_global(home).and_then(|cfg| cfg.mcp_clients()) else {
            return Ending::BestEffort;
        };
        let Some(client) = clients.get(&slug) else {
            return Ending::BestEffort;
        };
        if client.issuer != pinned_issuer || pinned_issuer != auth.issuer {
            return Ending::BestEffort;
        }
        let Ok((id, secret)) = super::_registrations::host_credentials(home, client) else {
            return Ending::BestEffort;
        };
        if id != client_id || secret.as_deref().map(|s| sha256_hex(s.as_bytes())) != secret_digest {
            return Ending::BestEffort;
        }
        secret
    } else {
        let Some(company) = company else {
            return Ending::BestEffort;
        };
        let declared = reg_server.as_deref().and_then(|srv_name| {
            ProjectSlug::parse(srv_name).ok().and_then(|slug| {
                Configuration::load_company(&inspection, company)
                    .ok()?
                    .mcp_servers(LayerKind::Company)
                    .ok()?
                    .get(&slug)?
                    .sign_in
                    .as_ref()?
                    .client
                    .as_ref()?
                    .secret
                    .as_deref()
                    .and_then(|r| {
                        resolve_secret_from(&inspection, &SecretSource::Company(company.clone()), r)
                            .ok()
                    })
            })
        });
        match (declared, dcr_secret) {
            (Some(secret), _) => Some(secret),
            (None, None) => None,
            (None, Some(raw)) => match StateCredentialKey::load(&inspection).and_then(|key| {
                key.decrypt(
                    CredentialAad::McpRegistrationClientSecret { return_id },
                    &raw,
                )
            }) {
                Ok(plain) => Some(plain),
                Err(error) => {
                    tracing::warn!(
                        event = "mcp_revoke_client_secret_unreadable",
                        company = %company,
                        server = server_name,
                        reason = %error,
                        "skipping best-effort OAuth revocation because dynamic client_secret could not be decrypted"
                    );
                    return Ending::BestEffort;
                }
            },
        }
    };

    revoke_direct(
        &auth,
        &client_id,
        client_secret.as_deref(),
        login.refresh_token.as_deref(),
        &login.access_token,
    );
    Ending::BestEffort
}

fn oauth_client_config(
    registration: &Registration,
    client_secret: Option<&str>,
) -> OAuthClientConfig {
    let mut cfg = OAuthClientConfig::new(
        registration.client_id.clone(),
        registration.return_address.clone(),
    );
    if let Some(secret) = client_secret {
        cfg = cfg.with_client_secret(secret.to_owned());
    }
    cfg
}

/// Start an OAuth 2.1 PKCE S256 authorization flow through `rmcp`'s
/// `AuthorizationManager`, returning `(auth_link, state, code_verifier)`.
pub(super) fn start_oauth_authorization(
    server_url: &str,
    auth: &DiscoveredAuth,
    registration: &Registration,
    client_secret: Option<&str>,
    scopes: &[String],
    extra: &[(&str, &str)],
    signed_return: bool,
) -> Result<(String, String, String), McpError> {
    let state_store = InMemoryStateStore::new();
    let mut manager = _discover::auth_manager(server_url, auth)?;
    manager.set_state_store(state_store.clone());
    manager
        .configure_client(oauth_client_config(registration, client_secret))
        .map_err(|error| McpError::Server {
            server: server_url.to_owned(),
            cause: format!("failed to configure OAuth client: {error}"),
        })?;
    let scope_refs: Vec<&str> = scopes.iter().map(String::as_str).collect();
    let (mut auth_url, state, pkce_verifier) = _http::run_async(server_url, async {
        let raw_url = manager
            .get_authorization_url(&scope_refs)
            .await
            .map_err(|error| McpError::Server {
                server: server_url.to_owned(),
                cause: format!("failed to build OAuth authorization URL: {error}"),
            })?;
        let parsed = url::Url::parse(&raw_url).map_err(|error| McpError::Server {
            server: server_url.to_owned(),
            cause: format!("invalid authorization URL: {error}"),
        })?;
        let state = parsed
            .query_pairs()
            .find_map(|(k, v)| (k == "state").then(|| v.into_owned()))
            .ok_or_else(|| McpError::Server {
                server: server_url.to_owned(),
                cause: "authorization URL missing `state` parameter".into(),
            })?;
        let stored = state_store
            .load(&state)
            .await
            .map_err(|error| McpError::Server {
                server: server_url.to_owned(),
                cause: format!("failed to load PKCE state: {error}"),
            })?
            .ok_or_else(|| McpError::Server {
                server: server_url.to_owned(),
                cause: "PKCE state missing from OAuth manager".into(),
            })?;
        Ok::<_, McpError>((parsed, state, stored.pkce_verifier))
    })??;

    if !extra.is_empty() {
        auth_url.query_pairs_mut().extend_pairs(extra);
    }
    if signed_return {
        _issuer_proof::rewrite_response_type_for_signed_return(&mut auth_url).map_err(|cause| {
            McpError::Server {
                server: server_url.to_owned(),
                cause,
            }
        })?;
    }
    Ok((auth_url.into(), state, pkce_verifier))
}

/// Whose login it is. The account that signs in may be another party's.
pub(super) enum Owner<'a> {
    Operator,
    Member(&'a ProjectSlug, &'a Speaker),
    /// The company itself. Its link goes to the given person, or without one
    /// to the output of the command that asked for it.
    Company(&'a ProjectSlug, Option<&'a Speaker>),
}

/// A signed-in request must still belong to the same login at dispatch.
pub(super) struct Grant {
    company: String,
    person: String,
    server: String,
    generation: i64,
    return_id: String,
    renewed: bool,
}

impl Grant {
    pub(super) fn check(&self, home: &Home) -> Result<(), McpError> {
        let key = LoginKey {
            company: &self.company,
            person: &self.person,
            server: &self.server,
        };
        let stale = || key.error("login was removed before the request");
        let db = StateRead::open(home)?.ok_or_else(stale)?;
        if key.current_generation(db.conn(), db.path())? != self.generation
            || !key
                .query_raw_login(db.conn(), db.path())?
                .is_some_and(|row| row.return_id == self.return_id && row.checked != 0)
        {
            return Err(stale());
        }
        Ok(())
    }
}

const OPERATOR: (&str, &str) = ("", "");

/// Retire the distinct login keys that depend on this registration. A key
/// with pending consent and no login still has in-flight work to fence.
pub(super) fn clear_registration(
    tx: &Connection,
    path: &Path,
    return_id: &str,
    now: Timestamp,
) -> Result<(), StateDbError> {
    let keys = {
        let mut stmt = tx
            .prepare(
                "SELECT company, person, server FROM mcp_logins WHERE return_id = ?1
             UNION SELECT company, person, server FROM mcp_sign_ins
             WHERE return_id = ?1 AND state IN ('open', 'exchanging')",
            )
            .map_err(StateDbError::sqlite(path))?;
        stmt.query_map([return_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(StateDbError::sqlite(path))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(StateDbError::sqlite(path))?
    };
    for (company, person, server) in &keys {
        LoginKey {
            company,
            person,
            server,
        }
        .clear(tx, path, now)?;
    }
    Ok(())
}

pub(super) fn cancel_redirect(
    conn: &Connection,
    path: &Path,
    return_id: &str,
    now: Timestamp,
) -> Result<(), StateDbError> {
    conn.execute(
        "UPDATE mcp_sign_ins SET state='cancelled', closed_at=?1, code_verifier=NULL, nonce=NULL
        WHERE company=?2 AND person=?3 AND return_id=?4 AND state IN ('open','exchanging')",
        params![now.to_string(), OPERATOR.0, OPERATOR.1, return_id],
    )
    .map_err(StateDbError::sqlite(path))?;
    Ok(())
}

impl<'a> LoginKey<'a> {
    fn operator(server: &'a str) -> Self {
        Self {
            company: OPERATOR.0,
            person: OPERATOR.1,
            server,
        }
    }

    fn is_operator(self) -> bool {
        (self.company, self.person) == OPERATOR
    }

    fn is_company_itself(self) -> bool {
        !self.company.is_empty() && self.person == COMPANY_ITSELF
    }

    fn sign_in_needed(self) -> McpError {
        McpError::CompanySignInNeeded {
            server: self.server.to_owned(),
            company: self.company.to_owned(),
        }
    }

    /// Whether ending a grant of `account` at `issuer` could end another login
    /// kept here. An authorization server may end everything an account granted
    /// to one project, whichever of its clients asked, and nothing on this
    /// computer tells which clients share a project. So the issuer and the
    /// account decide, and an unknown one counts as the same. It matters where
    /// a company's own login is on either side.
    pub(super) fn shares_grant(self, home: &Home, issuer: &str, account: Option<&str>) -> bool {
        let shared = StateRead::open(home).and_then(|read| {
            let Some(read) = read else { return Ok(false) };
            read.conn()
                .query_row(
                    "SELECT EXISTS(
                       SELECT 1 FROM (
                         SELECT company, person, server, return_id, account FROM mcp_logins
                         UNION ALL
                         SELECT company, person, server, return_id, account FROM mcp_sign_ins
                         WHERE state = 'exchanging'
                       ) kept LEFT JOIN mcp_registrations r ON r.return_id = kept.return_id
                       WHERE NOT (kept.company = ?1 AND kept.person = ?2 AND kept.server = ?3)
                         AND (?4 = '' OR COALESCE(r.issuer, '') IN ('', ?4))
                         AND (?5 IS NULL OR COALESCE(kept.account, NULLIF(kept.person, ''), ?5) = ?5)
                         AND (?6 OR (kept.company != '' AND kept.person = '')))",
                    params![
                        self.company,
                        self.person,
                        self.server,
                        issuer,
                        account,
                        self.is_company_itself()
                    ],
                    |r| r.get(0),
                )
                .map_err(StateDbError::sqlite(read.path()))
        });
        match shared {
            Ok(shared) => shared,
            Err(error) => {
                tracing::warn!(
                    event = "mcp_revocation_withheld",
                    company = self.company,
                    server = self.server,
                    reason = %error,
                    "not asking for revocation because the other logins could not be read"
                );
                true
            }
        }
    }

    fn error(self, cause: &str) -> McpError {
        McpError::Server {
            server: self.server.to_owned(),
            cause: cause.to_owned(),
        }
    }

    fn credential_error(self, error: StateDbError) -> StateDbError {
        match error {
            StateDbError::Invalid { path, .. } if self.is_operator() => StateDbError::Invalid {
                path,
                message: format!(
                    "Cannot read the machine login for `{0}`. Restore the matching {STATE_KEY_SECRET} or run `instrukt mcp sign-out {0}` to clear it.",
                    self.server
                ),
            },
            other => other,
        }
    }

    fn ready(
        self,
        generation: i64,
        return_id: &str,
        (header, logins): (Login, Vec<Login>),
        renewed: bool,
    ) -> CallLogin {
        CallLogin::Ready(ReadyLogin {
            scrub: Scrub::new(logins),
            authorization: Some(header.value),
            grant: Some(Grant {
                company: self.company.into(),
                person: self.person.into(),
                server: self.server.into(),
                generation,
                return_id: return_id.into(),
                renewed,
            }),
        })
    }

    pub(super) fn clear(
        self,
        tx: &Connection,
        path: &Path,
        now: Timestamp,
    ) -> Result<usize, StateDbError> {
        let now_str = now.to_string();
        let mut affected = 0;
        tx.execute(
            "INSERT INTO mcp_generations (company, person, server, generation)
             VALUES (?1, ?2, ?3, 1)
             ON CONFLICT(company, person, server) DO UPDATE SET generation = generation + 1",
            params![self.company, self.person, self.server],
        )
        .map_err(StateDbError::sqlite(path))?;
        affected += tx
            .execute(
                "DELETE FROM mcp_logins WHERE company = ?1 AND person = ?2 AND server = ?3",
                params![self.company, self.person, self.server],
            )
            .map_err(StateDbError::sqlite(path))?;
        affected += tx
            .execute(
                "UPDATE mcp_sign_ins
                 SET state = 'cancelled', closed_at = ?4, code_verifier = NULL, nonce = NULL
                 WHERE company = ?1 AND person = ?2 AND server = ?3 AND state IN ('open', 'exchanging')",
                params![self.company, self.person, self.server, now_str],
            )
            .map_err(StateDbError::sqlite(path))?;

        Ok(affected)
    }

    fn has_pending(self, home: &Home) -> Result<bool, StateDbError> {
        let Some(read) = StateRead::open(home)? else {
            return Ok(false);
        };
        read.conn()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM mcp_sign_ins
            WHERE company=?1 AND person=?2 AND server=?3 AND state IN ('open','exchanging'))",
                params![self.company, self.person, self.server],
                |r| r.get(0),
            )
            .map_err(StateDbError::sqlite(read.path()))
    }

    pub(super) fn expire(
        self,
        conn: &Connection,
        path: &Path,
        now: Timestamp,
        digest: Option<&str>,
    ) -> Result<(), StateDbError> {
        // A late response may close only its own exchange. A new caller can also
        // retire an abandoned exchange before looking for a pending sign-in.
        conn.execute(
            "UPDATE mcp_sign_ins SET state='expired', closed_at=?1, code_verifier=NULL, nonce=NULL
             WHERE company=?2 AND person=?3 AND server=?4 AND state IN ('open','exchanging')
               AND expires_at <= ?1 AND (?5 IS NULL OR state_digest=?5)",
            params![
                now.to_string(),
                self.company,
                self.person,
                self.server,
                digest
            ],
        )
        .map_err(StateDbError::sqlite(path))?;
        if self.is_operator() && digest.is_none() {
            let removed = conn.execute(
                "DELETE FROM mcp_sign_ins WHERE company=?1 AND person=?2 AND julianday(closed_at) <= julianday(?3)-1",
                params![self.company, self.person, now.to_string()],
            ).map_err(StateDbError::sqlite(path))?;
            if removed > 0 {
                super::_registrations::prune_retired_host_clients(conn, path)?;
            }
        }
        Ok(())
    }
}

/// What the caller needs from a sign-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SignInPurpose {
    /// A login for a call, which waits for the person to sign in.
    Call,
    /// A fresh link where the owner receives it, without waiting for it.
    SendLink,
}

pub(super) struct ResolveSignInRequest<'a> {
    pub purpose: SignInPurpose,
    pub home: &'a Home,
    pub owner: Owner<'a>,
    pub server: &'a McpServer,
    pub rejected: Option<&'a ReadyLogin>,
    pub now: Timestamp,
    pub meter: Option<&'a instrukt_outside::CallMeter>,
    pub caller: &'a str,
    pub sign_in_dm: &'a dyn Fn(super::SignInDirectMessage<'_>) -> Result<(), String>,
}

pub(super) fn resolve_sign_in_login(req: ResolveSignInRequest<'_>) -> Result<CallLogin, McpError> {
    let ResolveSignInRequest {
        purpose,
        home,
        owner,
        server,
        rejected,
        now,
        meter,
        caller,
        sign_in_dm,
    } = req;
    let (company, speaker, person) = match owner {
        Owner::Operator => (None, None, String::new()),
        Owner::Company(company, recipient) => (Some(company), recipient, COMPANY_ITSELF.to_owned()),
        Owner::Member(company, speaker) => {
            let email = speaker
                .email
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| McpError::Server {
                    server: server.name.to_string(),
                    cause: format!(
                        "speaker {speaker} has no recorded email address, which sign-in requires"
                    ),
                })?;
            (Some(company), Some(speaker), email.to_lowercase())
        }
    };
    let login_key = match company {
        Some(company) => LoginKey::new(company, &person, server.name.as_str()),
        None => LoginKey::operator(server.name.as_str()),
    };
    // The account the company designates; the login answers to it and to nothing else.
    let designated = if login_key.is_company_itself() {
        Some(server.company_account().ok_or_else(|| {
            login_key.error("the company declares no `sign_in.company_account` for it")
        })?)
    } else {
        None
    };
    // A company's call is served or refused; only an administrator starts its sign-in.
    let unattended = designated.is_some() && purpose == SignInPurpose::Call;
    let require_company =
        || company.ok_or_else(|| login_key.error("machine sign-in requires a host client"));
    let sign_in_cfg = server.sign_in.clone().unwrap_or_default();
    let inspection = home.clone();
    let global = Configuration::load_global(&inspection)?;
    let ingress_url_opt = global.ingress_url()?;

    // 1. Pre-check declared client registration (no network call) so rotated/switched
    //    credentials retire old logins before any cached token is honored.
    let (prechecked_reg, declared_client_signed_return): (Option<Registration>, Option<bool>) =
        if let Some(ref client_ref) = sign_in_cfg.client_ref {
            let slug = ProjectSlug::parse(client_ref).map_err(|e| McpError::Server {
                server: server.name.to_string(),
                cause: e.to_string(),
            })?;
            let clients = global.mcp_clients()?;
            let host_client = clients.get(&slug).ok_or_else(|| McpError::Server {
                server: server.name.to_string(),
                cause: format!("global `mcp_clients.{client_ref}` is not declared"),
            })?;
            (
                Some(ensure_host_client_registration(
                    home,
                    &slug,
                    host_client,
                    ingress_url_opt.as_deref(),
                    now,
                )?),
                Some(host_client.signed_return),
            )
        } else if let Some(ref local_client) = sign_in_cfg.client {
            (
                Some(ensure_company_client_registration(
                    home,
                    require_company()?,
                    &server.name,
                    local_client,
                    "",
                    ingress_url_opt.as_deref(),
                    now,
                )?),
                Some(local_client.signed_return),
            )
        } else {
            (None, None)
        };

    // 2. Check cached login in mcp_logins (decrypting outside StateRead).
    let is_dynamic_client = sign_in_cfg.client_ref.is_none() && sign_in_cfg.client.is_none();
    let (mut generation, raw_cached, active_dynamic_reg) =
        if let Some(db) = StateRead::open(&inspection)? {
            let dynamic_reg = match (is_dynamic_client, company) {
                (true, Some(company)) => query_active_dynamic_registration_scopes(
                    db.conn(),
                    db.path(),
                    company.as_str(),
                    server.name.as_str(),
                )?,
                _ => None,
            };
            (
                login_key.current_generation(db.conn(), db.path())?,
                login_key.query_raw_login(db.conn(), db.path())?,
                dynamic_reg,
            )
        } else {
            (0, None, None)
        };
    let prior = rejected.and_then(|r| r.grant.as_ref());
    if let Some(grant) = prior
        && (grant.generation != generation
            || grant.company != login_key.company
            || grant.person != login_key.person
            || grant.server != login_key.server
            || raw_cached
                .as_ref()
                .is_none_or(|row| row.return_id != grant.return_id))
    {
        return Err(login_key.error("login changed after rejection"));
    }
    let rejected_access_token = rejected
        .and_then(|r| r.authorization.as_deref())
        .and_then(|v| v.strip_prefix("Bearer "));
    let cached = match raw_cached {
        Some(raw) => {
            let login = StateCredentialKey::load(&inspection)
                .and_then(|key| login_key.decrypt_login(raw, &key))
                .map_err(|error| login_key.credential_error(error))?;
            Some(login)
        }
        None => None,
    };

    if unattended && cached.is_none() && !login_key.has_pending(home)? {
        return Err(login_key.sign_in_needed());
    }

    let issued_for_declaration = |row: &StoredLogin| {
        row.resource == server.url
            && designated.is_none_or(|account| row.account.as_deref() == Some(account))
    };
    let desired_dcr_scopes = canonical_dcr_scopes(&sign_in_cfg.scopes);
    if let Some(ref row) = cached
        && issued_for_declaration(row)
        && prechecked_reg
            .as_ref()
            .is_none_or(|reg| reg.return_id == row.return_id)
        && (!is_dynamic_client
            || active_dynamic_reg
                .as_ref()
                .is_some_and(|(rid, sc)| *rid == row.return_id && *sc == desired_dcr_scopes))
        && cached_login_usable(
            &row.access_token,
            row.checked,
            row.expires_at.as_deref(),
            rejected_access_token,
            now,
        )
    {
        return Ok(login_key.ready(
            generation,
            &row.return_id,
            bearer_logins(server.name.as_str(), row.access_token.clone()),
            false,
        ));
    }

    // 3. Discover AS metadata and enforce security gates before resolving any client secret.
    let auth = discover_auth(&server.url, server.name.as_str(), caller, meter)?;
    if !auth.report.pkce_s256_supported {
        return Err(McpError::Server {
            server: server.name.to_string(),
            cause: "authorization server does not advertise PKCE `S256`".into(),
        });
    }
    let offer = _discover::signed_return_offer(&auth.metadata);
    let pre_plan = _issuer_proof::pre_registration_decision(
        server.name.as_str(),
        &auth.issuer,
        auth.report.iss_parameter_supported,
        sign_in_cfg.accept_return_without_issuer,
        offer.as_ref(),
        declared_client_signed_return,
    )
    .map_err(|cause| McpError::Server {
        server: server.name.to_string(),
        cause,
    })?;
    if company.is_some() && sign_in_cfg.identity.is_none() && !auth.report.openid_provider {
        return Err(McpError::Server {
            server: server.name.to_string(),
            cause: "authorization server is not an OpenID Provider (missing UserInfo or JWKS); declare `sign_in.identity`".into(),
        });
    }
    let auth_endpoint = auth
        .authorization_endpoint()
        .ok_or_else(|| McpError::Server {
            server: server.name.to_string(),
            cause: "authorization server metadata omits `authorization_endpoint`".into(),
        })?;
    let token_endpoint = auth.token_endpoint().ok_or_else(|| McpError::Server {
        server: server.name.to_string(),
        cause: "authorization server metadata omits `token_endpoint`".into(),
    })?;
    if !instrukt_core::config::mcp_address_admitted(auth_endpoint)
        || !instrukt_core::config::mcp_address_admitted(token_endpoint)
    {
        return Err(McpError::Server {
            server: server.name.to_string(),
            cause: "authorization server endpoints must be https (or loopback http)".into(),
        });
    }

    // Never transmit a client secret to an unpinned issuer.
    let mut retired_id = None;
    let (registration, client_secret) = if let Some(ref client_ref) = sign_in_cfg.client_ref {
        let slug = ProjectSlug::parse(client_ref).map_err(|e| McpError::Server {
            server: server.name.to_string(),
            cause: e.to_string(),
        })?;
        let clients = global.mcp_clients()?;
        let host_client = clients.get(&slug).ok_or_else(|| McpError::Server {
            server: server.name.to_string(),
            cause: format!("global `mcp_clients.{client_ref}` is not declared"),
        })?;
        if auth.issuer != host_client.issuer {
            return Err(McpError::Server {
                server: server.name.to_string(),
                cause: format!(
                    "discovered authorization server `{}` does not match host client `mcp_clients.{client_ref}` pinned issuer `{}`",
                    auth.issuer, host_client.issuer
                ),
            });
        }
        let reg = match prechecked_reg {
            Some(reg) => reg,
            None => ensure_host_client_registration(
                home,
                &slug,
                host_client,
                ingress_url_opt.as_deref(),
                now,
            )?,
        };
        let secret = host_client
            .secret
            .as_deref()
            .map(|r| resolve_secret_from(home, &SecretSource::Machine, r))
            .transpose()?;
        (reg, secret)
    } else if let Some(ref local_client) = sign_in_cfg.client {
        let company = require_company()?;
        let reg = ensure_company_client_registration(
            home,
            company,
            &server.name,
            local_client,
            &auth.issuer,
            ingress_url_opt.as_deref(),
            now,
        )?;
        let secret = local_client
            .secret
            .as_deref()
            .map(|r| resolve_secret_from(home, &SecretSource::Company(company.clone()), r))
            .transpose()?;
        (reg, secret)
    } else {
        let ingress_url = ingress_url_opt.as_deref().ok_or_else(|| McpError::Server {
            server: server.name.to_string(),
            cause: "global `ingress.url` must be configured for MCP sign-in".into(),
        })?;
        let ask_signed_return = matches!(pre_plan, PreRegistrationPlan::AskDynamicSignedReturn(_));
        let (reg, retired) = ensure_dynamic_registration(DynamicRegistrationRequest {
            home,
            company: require_company()?,
            server: &server.name,
            auth: &auth,
            ingress_url,
            scopes: &sign_in_cfg.scopes,
            ask_signed_return,
            has_cached_login: cached.is_some(),
            login_key,
            generation,
            now,
        })?;
        if let Some(retired) = retired {
            retired_id = Some(retired.return_id);
            generation = retired.generation;
        }
        let secret = reg.client_secret.clone();
        (reg, secret)
    };

    // Refresh before opening the interactive return path.
    if let Some(ref row) = cached {
        if !issued_for_declaration(row) || row.return_id != registration.return_id {
            // Retiring a dynamic registration already deletes all its logins.
            let retired_here = retired_id.as_deref() == Some(row.return_id.as_str());
            if !retired_here {
                let mut db = StateDb::open(home)?;
                let path = db.path().to_path_buf();
                generation = db.write::<_, StateDbError>(|tx| {
                    let unchanged = login_key
                        .query_raw_login(tx, &path)?
                        .is_some_and(|current| {
                            current.resource == row.resource
                                && current.return_id == row.return_id
                                && current.raw_access_token == row.raw_access_token
                                && current.raw_refresh_token == row.raw_refresh_token
                        });
                    if !unchanged || login_key.current_generation(tx, &path)? != generation {
                        return Err(StateDbError::invalid(&path, "login changed during removal"));
                    }
                    login_key.clear(tx, &path, Timestamp::now())?;
                    login_key.current_generation(tx, &path)
                })?;
            }
            if !issued_for_declaration(row) || !retired_here {
                best_effort_revoke_token(RevokeTokenRequest {
                    home,
                    company,
                    login_key,
                    caller,
                    login: row,
                    meter,
                });
            }
        } else {
            let renewal = Renewal {
                key: login_key,
                home,
                generation,
                target: OAuthTarget::from_mcp(server),
                auth: &auth,
                registration: &registration,
                client_secret: client_secret.as_deref(),
                rejected: rejected_access_token,
                spent: prior.is_some_and(|g| g.renewed),
                now: None,
            };
            match renewal.try_refresh_login()? {
                RenewalResult::Ready(login) => return Ok(login),
                RenewalResult::Removed(next) => generation = next,
            }
        }
    }

    // An unattended call may complete a return that has arrived, and starts nothing.
    if unattended && !login_key.has_pending(home)? {
        return Err(login_key.sign_in_needed());
    }
    if ingress_url_opt.is_none() {
        return Err(login_key.error("global `ingress.url` must be configured for MCP sign-in"));
    }
    let store = SignInStore::open(&global)
        .map_err(|_| login_key.error("the cluster NATS endpoint is unavailable for MCP sign-in"))?;
    let claimed = ClaimedReturn {
        login_key,
        target: OAuthTarget::from_mcp(server),
        auth: &auth,
        registration: &registration,
        client_secret: client_secret.as_deref(),
        sign_in_dm,
    };
    if unattended {
        return _company::complete_waiting_return(home, &store, generation, claimed);
    }
    let pin = _issuer_proof::finalize_pin(
        server.name.as_str(),
        &auth.issuer,
        pre_plan,
        registration.signed_return,
    )
    .map_err(|cause| McpError::Server {
        server: server.name.to_string(),
        cause,
    })?;

    // Only the transaction that creates the sign-in may present its authorization URL.
    let is_signed_return = pin.kind() == IssuerProofKind::SignedReturn;
    let mut scopes = if !sign_in_cfg.scopes.is_empty() {
        sign_in_cfg.scopes.clone()
    } else if login_key.is_operator() {
        auth.initial_scopes.clone()
    } else {
        auth.report.scopes_supported.clone()
    };
    if company.is_some() && sign_in_cfg.identity.is_none() {
        for req in ["openid", "email"] {
            if !scopes.iter().any(|s| s == req) {
                scopes.push(req.to_owned());
            }
        }
    } else if is_signed_return && !scopes.iter().any(|s| s == "openid") {
        scopes.push("openid".to_owned());
    }
    let scope_param = scopes.join(" ");
    let nonce = (sign_in_cfg.identity.is_none() || is_signed_return)
        .then(random_base64url_256)
        .transpose()?;
    let mut extra: Vec<(&str, &str)> = Vec::new();
    if let Some(nonce) = nonce.as_deref() {
        extra.push(("nonce", nonce));
    }
    if let Some(account) = designated
        && auth.report.openid_provider
    {
        // Offer the right account, and ask again: a provider may give a
        // renewable login only when it asks for consent.
        extra.extend([("login_hint", account), ("prompt", "consent")]);
    }
    let (auth_link, state, code_verifier) = start_oauth_authorization(
        &server.url,
        &auth,
        &registration,
        client_secret.as_deref(),
        &scopes,
        &extra,
        is_signed_return,
    )?;
    let state_digest = sha256_hex(state.as_bytes());
    let waiter_id = random_hex_128()?;
    let expires_at = now
        .checked_add(jiff::SignedDuration::from_secs(
            if login_key.is_operator() {
                OPERATOR_SIGN_IN_LIFETIME_SECS
            } else {
                COMPANY_SIGN_IN_LIFETIME_SECS
            },
        ))
        .unwrap_or(now);
    let waiting_until = now
        .checked_add(jiff::SignedDuration::from_secs(SIGN_IN_WAIT_SECS as i64))
        .unwrap_or(now);

    // Provision/load INSTRUKT_STATE_KEY and encrypt PKCE code_verifier outside state/writer.lock.
    let state_key = if login_key.has_pending(home)? {
        StateCredentialKey::load(home).map_err(|error| login_key.credential_error(error))?
    } else {
        StateCredentialKey::ensure(home)?
    };
    let encrypted_code_verifier = state_key.encrypt(
        CredentialAad::McpSignInCodeVerifier {
            state_digest: &state_digest,
        },
        &code_verifier,
    )?;

    let replaced_link = if login_key.is_operator() {
        None
    } else {
        replaceable_link(home, login_key, &store, purpose, now)?
    };

    let pending = {
        let mut db = StateDb::open(home)?;
        let path = db.path().to_path_buf();
        let outcome: Result<PendingSignIn, String> = db.write::<_, StateDbError>(|tx| {
            let current_gen = login_key.current_generation(tx, &path)?;
            if generation != current_gen || !registration.active(tx, &path)? {
                return Ok(Err("login or registration changed during sign-in".into()));
            }
            if (login_key.is_operator() || retired_id.is_some()) && login_key.query_raw_login(tx, &path)?.is_some() {
                return Ok(Err("another caller completed sign-in. Repeat the command".into()));
            }
            login_key.expire(tx, &path, Timestamp::now(), None)?;
            if let Some(digest) = &replaced_link {
                tx.execute(
                    "UPDATE mcp_sign_ins
                     SET state='expired', failure='a newer sign-in link replaced it', closed_at=?1,
                         code_verifier=NULL, nonce=NULL
                     WHERE state_digest=?2 AND state='open'",
                    params![now.to_string(), digest],
                )
                .map_err(StateDbError::sqlite(&path))?;
            }
            let pending = match PendingSignIn::load_existing(
                tx,
                &path,
                login_key.company,
                login_key.person,
                login_key.server,
                &state_key,
            ).map_err(|error| login_key.credential_error(error))? {
                Some(Ok(existing)) if login_key.is_operator() && (
                    existing.generation != generation || existing.resource != server.url ||
                    existing.return_id != registration.return_id || existing.pin != pin
                ) => {
                    tx.execute("UPDATE mcp_sign_ins SET state='cancelled', closed_at=?1, code_verifier=NULL,nonce=NULL
                        WHERE state_digest=?2", params![now.to_string(),existing.state_digest]).map_err(StateDbError::sqlite(&path))?;
                    return Ok(Err("sign-in settings changed. Repeat the command to start again".into()));
                }
                Some(Ok(existing)) => existing,
                Some(Err(cause)) => return Ok(Err(cause)),
                None => PendingSignIn::insert_new(
                    tx,
                    &path,
                    NewSignInRow {
                        state_digest: &state_digest,
                        company: login_key.company,
                        person: login_key.person,
                        server: server.name.as_str(),
                        return_id: &registration.return_id,
                        resource: &server.url,
                        scopes: &scope_param,
                        generation: current_gen,
                        speaker,
                        account: designated,
                        code_verifier: &code_verifier,
                        encrypted_code_verifier: &encrypted_code_verifier,
                        nonce: nonce.as_deref(),
                        created_at: now,
                        expires_at,
                        pin,
                    },
                )?,
            };

            if speaker.is_none() || purpose == SignInPurpose::SendLink {
                return Ok(Ok(pending));
            }
            tx.execute(
                "INSERT INTO mcp_sign_in_waiters (state_digest, waiter, waiting_until)
                 VALUES (?1, ?2, ?3)",
                params![pending.state_digest, waiter_id, waiting_until.to_string()],
            )
            .map_err(StateDbError::sqlite(&path))?;

            Ok(Ok(pending))
        })?;
        outcome.map_err(|cause| McpError::Server {
            server: server.name.to_string(),
            cause,
        })?
    };

    let Some(company) = company else {
        if pending.state_digest == state_digest {
            return Ok(CallLogin::Consent(Consent::Authorize(auth_link)));
        }
        if pending.code_verifier.is_none() {
            return Err(login_key.error("missing PKCE verifier"));
        }
        if pending.exchanging {
            return Ok(CallLogin::Consent(Consent::Exchanging));
        }
        let entry = store
            .claim(&pending.state_digest)
            .map_err(|_| login_key.error("could not claim the sign-in return"))?;
        let Some(entry) = entry else {
            return Ok(CallLogin::Consent(Consent::Pending));
        };
        let login = complete_claimed_return(home, claimed, &pending, entry, None)?;
        return Ok(login_key.ready(generation, &registration.return_id, login, false));
    };

    // Only the transaction winner that created a new `open` sign-in row sends
    // its freshly generated authorization link directly through the connector
    // outside any database lock (no DB outbox / 250ms polling worker).
    let created_new = pending.state_digest == state_digest;
    if created_new && speaker.is_none() {
        return Ok(CallLogin::Consent(Consent::Authorize(auth_link)));
    }
    if created_new {
        let message = match designated {
            Some(account) => format!(
                "Connect {company} to {} here. Sign in with {account}. The link works for one day: {auth_link}",
                server.name
            ),
            None => format!(
                "Sign in to {} here. The link works for one day: {auth_link}",
                server.name
            ),
        };
        if let Err(cause) = (sign_in_dm)(super::SignInDirectMessage {
            company,
            connector: &pending.connector,
            conversation: &pending.conversation,
            recipient: &pending.recipient,
            text: &message,
        }) {
            if let Ok(mut db) = StateDb::open(home) {
                let path = db.path().to_path_buf();
                let _ = db.write::<_, StateDbError>(|tx| {
                    tx.execute(
                        "UPDATE mcp_sign_ins
                         SET state = 'undelivered', failure = ?1, closed_at = ?2, code_verifier = NULL, nonce = NULL
                         WHERE state_digest = ?3 AND state = 'open'",
                        params![cause, Timestamp::now().to_string(), pending.state_digest],
                    )
                    .map_err(StateDbError::sqlite(&path))?;
                    tx.execute(
                        "DELETE FROM mcp_sign_in_waiters WHERE state_digest = ?1 AND waiter = ?2",
                        params![pending.state_digest, waiter_id],
                    )
                    .map_err(StateDbError::sqlite(&path))?;
                    Ok(())
                });
            }
            return Err(McpError::Server {
                server: server.name.to_string(),
                cause: format!("sign-in did not complete: {cause}"),
            });
        }
    }

    if purpose == SignInPurpose::SendLink {
        // A sign-in kept instead of replaced already has its return on the way.
        return Ok(CallLogin::Consent(if created_new {
            Consent::Pending
        } else {
            Consent::Exchanging
        }));
    }

    // Company callers wait for a direct message and can share completion.
    let deadline = Instant::now() + Duration::from_secs(SIGN_IN_WAIT_SECS);
    let result = wait_and_complete(home, &store, claimed, &pending, deadline);

    if let Ok(mut db) = StateDb::open(home) {
        let path = db.path().to_path_buf();
        let _ = db.write::<_, StateDbError>(|tx| {
            tx.execute(
                "DELETE FROM mcp_sign_in_waiters WHERE state_digest = ?1 AND waiter = ?2",
                params![pending.state_digest, waiter_id],
            )
            .map_err(StateDbError::sqlite(&path))?;
            Ok(())
        });
    }
    result.map(|login| login_key.ready(generation, &registration.return_id, login, false))
}

/// The open sign-in a fresh link takes the place of: any when a link is asked
/// for, otherwise one old enough that its link may be lost. One whose return has
/// arrived is kept, so signing in and then asking again never asks twice.
fn replaceable_link(
    home: &Home,
    login_key: LoginKey<'_>,
    store: &SignInStore,
    purpose: SignInPurpose,
    now: Timestamp,
) -> Result<Option<String>, McpError> {
    let made_before = match purpose {
        SignInPurpose::SendLink => now,
        SignInPurpose::Call => now
            .checked_sub(jiff::SignedDuration::from_secs(FRESH_LINK_AFTER_SECS))
            .unwrap_or(now),
    };
    let Some(read) = StateRead::open(home)? else {
        return Ok(None);
    };
    let digest: Option<String> = read
        .conn()
        .query_row(
            "SELECT state_digest FROM mcp_sign_ins
             WHERE company = ?1 AND person = ?2 AND server = ?3 AND state = 'open'
               AND julianday(created_at) <= julianday(?4)",
            params![
                login_key.company,
                login_key.person,
                login_key.server,
                made_before.to_string()
            ],
            |r| r.get(0),
        )
        .optional()
        .map_err(StateDbError::sqlite(read.path()))?;
    let Some(digest) = digest else {
        return Ok(None);
    };
    let returned = store
        .has_return(&digest)
        .map_err(|_| login_key.error("could not check for the sign-in return"))?;
    Ok((!returned).then_some(digest))
}

fn wait_and_complete(
    home: &Home,
    store: &SignInStore,
    claimed: ClaimedReturn<'_>,
    pending: &PendingSignIn,
    deadline: Instant,
) -> Result<(Login, Vec<Login>), McpError> {
    let ClaimedReturn {
        login_key, target, ..
    } = claimed;
    loop {
        if let Ok(Some(entry)) = store.claim(&pending.state_digest) {
            return complete_claimed_return(home, claimed, pending, entry, None);
        }

        let (status, completed_raw_token) = {
            let read = StateRead::open(home)?.ok_or_else(|| McpError::Server {
                server: target.server_name.to_owned(),
                cause: "pending sign-in record disappeared".into(),
            })?;
            let status: Option<(String, Option<String>)> = read
                .conn()
                .query_row(
                    "SELECT state, failure FROM mcp_sign_ins WHERE state_digest = ?1",
                    [pending.state_digest.as_str()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(StateDbError::sqlite(read.path()))?;
            let token = if status.as_ref().is_some_and(|(s, _)| s == "completed") {
                login_key
                    .query_raw_login(read.conn(), read.path())?
                    .map(|row| row.raw_access_token)
            } else {
                None
            };
            (status, token)
        };
        let Some((state, failure)) = status else {
            return Err(McpError::Server {
                server: target.server_name.to_owned(),
                cause: "pending sign-in record disappeared".into(),
            });
        };
        match state.as_str() {
            "completed" => {
                if let Some(raw_access) = completed_raw_token {
                    let key = StateCredentialKey::load(home)?;
                    let access_token = key.decrypt(login_key.access_aad(), &raw_access)?;
                    return Ok(bearer_logins(target.server_name, access_token));
                }
            }
            "cancelled" => {
                return Err(McpError::Server {
                    server: target.server_name.to_owned(),
                    cause: "sign-in was cancelled by a sign-out".into(),
                });
            }
            "declined" | "refused" | "failed" | "undelivered" | "expired" => {
                return Err(McpError::Server {
                    server: target.server_name.to_owned(),
                    cause: format!("sign-in did not complete: {}", failure.unwrap_or(state)),
                });
            }
            _ if Instant::now() >= deadline => {
                let msg = if state == "exchanging" {
                    "sign-in is being completed; please ask again shortly"
                } else {
                    "sign-in is pending; a sign-in link was sent by direct message"
                };
                return Err(McpError::Server {
                    server: target.server_name.to_owned(),
                    cause: msg.into(),
                });
            }
            _ => {}
        }

        std::thread::sleep(Duration::from_millis(100));
    }
}

pub(super) fn close_sign_in_failure(
    home: &Home,
    state_digest: &str,
    state_name: &str,
    cause: &str,
) -> bool {
    let mut db = match StateDb::open(home) {
        Ok(db) => db,
        Err(error) => {
            tracing::warn!(
                target: "instrukt_runner::mcp",
                event = "mcp_sign_in_close_failed",
                state = state_name,
                %error,
                "failed opening state database to close failed sign-in"
            );
            return false;
        }
    };
    let path = db.path().to_path_buf();
    match db.write::<_, StateDbError>(|tx| {
        let changed = tx
            .execute(
                "UPDATE mcp_sign_ins
                 SET state = ?1, failure = ?2, closed_at = ?3, code_verifier = NULL, nonce = NULL
                 WHERE state_digest = ?4 AND state = 'exchanging'",
                params![
                    state_name,
                    cause,
                    Timestamp::now().to_string(),
                    state_digest
                ],
            )
            .map_err(StateDbError::sqlite(&path))?;
        Ok(changed > 0)
    }) {
        Ok(changed) => changed,
        Err(error) => {
            tracing::warn!(
                target: "instrukt_runner::mcp",
                event = "mcp_sign_in_close_failed",
                state = state_name,
                %error,
                "failed committing closed state on sign-in row"
            );
            false
        }
    }
}

fn send_outcome_dm(
    login_key: LoginKey<'_>,
    pending: &PendingSignIn,
    server_name: &str,
    state_name: &str,
    failure: Option<&str>,
    sign_in_dm: &dyn Fn(super::SignInDirectMessage<'_>) -> Result<(), String>,
) {
    if login_key.is_operator() || pending.connector.is_empty() || pending.recipient.is_empty() {
        return;
    }
    let Ok(company) = ProjectSlug::parse(login_key.company) else {
        return;
    };
    let text = match state_name {
        "completed" if login_key.is_company_itself() => {
            format!("{company} is now connected to {server_name}.")
        }
        "refused" if login_key.is_company_itself() => format!(
            "That sign-in to {server_name} was not with {} and was not kept.",
            pending.account.as_deref().unwrap_or("the declared account")
        ),
        "declined" | "failed" if login_key.is_company_itself() => {
            let code = super::sanitize_oauth_error_code(failure);
            format!("Connecting {company} to {server_name} did not complete: {code}.")
        }
        "completed" => {
            format!("You're signed in to {server_name}. Say \"done\" and I'll carry on.")
        }
        "refused" => {
            format!("That sign-in to {server_name} was not for your address and was not kept.")
        }
        "declined" | "failed" => {
            let code = super::sanitize_oauth_error_code(failure);
            format!("The sign-in to {server_name} did not complete: {code}.")
        }
        _ => return,
    };
    if let Err(error) = (sign_in_dm)(super::SignInDirectMessage {
        company: &company,
        connector: &pending.connector,
        conversation: &pending.conversation,
        recipient: &pending.recipient,
        text: &text,
    }) {
        tracing::warn!(
            event = "mcp_sign_in_outcome_dm_failed",
            company = login_key.company,
            connector = pending.connector,
            server = server_name,
            state = state_name,
            error = %error,
            "best-effort MCP sign-in outcome direct message failed"
        );
    }
}

pub(super) struct ParsedTokenResponse {
    pub(super) access_token: String,
    pub(super) refresh_token: Option<String>,
    pub(super) granted_scopes: Option<String>,
    pub(super) expires_at: Option<String>,
    pub(super) id_token: Option<String>,
}

pub(super) fn parse_token_response(
    response: &OAuthTokenResponse,
    now: Timestamp,
) -> Result<ParsedTokenResponse, String> {
    let body = serde_json::to_value(response)
        .map_err(|error| format!("failed to inspect OAuth token response: {error}"))?;
    let token_type = body
        .get("token_type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !token_type.eq_ignore_ascii_case("Bearer") {
        return Err("unsupported OAuth token type".into());
    }
    let access_token = body
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "token response omitted access_token".to_owned())?;
    let refresh_token = body
        .get("refresh_token")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);
    let granted_scopes = body.get("scope").and_then(Value::as_str).map(str::to_owned);
    let expires_at = body
        .get("expires_in")
        .and_then(Value::as_i64)
        .filter(|&secs| secs > 0)
        .and_then(|secs| now.checked_add(jiff::SignedDuration::from_secs(secs)).ok())
        .map(|ts| ts.to_string());
    let id_token = body
        .get("id_token")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);
    Ok(ParsedTokenResponse {
        access_token,
        refresh_token,
        granted_scopes,
        expires_at,
        id_token,
    })
}

/// Complete any unexpired `open` company sign-in whose callers are no longer
/// waiting and whose OAuth return has arrived in cluster NATS (`UC-MA6`),
/// reusing [`complete_claimed_return`] and delivering the ask-again or failure
/// DM directly via `company_ports`. Zero network I/O when no such row exists.
pub fn complete_pending_company_sign_ins(
    home: &Home,
    env: &instrukt_core::config::Env,
    company_ports: &dyn crate::interfaces::CompanyPorts,
    meter: &instrukt_outside::CallMeter,
    now: Timestamp,
) {
    let now_str = now.to_string();
    let candidates: Vec<(String, String, String, String)> = {
        let Ok(Some(read)) = StateRead::open(home) else {
            return;
        };
        let Ok(mut stmt) = read.conn().prepare(
            "SELECT state_digest, company, person, server
             FROM mcp_sign_ins s
             WHERE s.company != ''
               AND s.server NOT LIKE 'inbox:%'
               AND s.state = 'open'
               AND s.expires_at > ?1
               AND NOT EXISTS (
                   SELECT 1 FROM mcp_sign_in_waiters w
                   WHERE w.state_digest = s.state_digest AND w.waiting_until > ?1
               )",
        ) else {
            return;
        };
        let Ok(rows) = stmt.query_map(params![now_str], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        }) else {
            return;
        };
        rows.filter_map(Result::ok).collect()
    };
    if candidates.is_empty() {
        return;
    }
    let Ok(global) = Configuration::load_global(home) else {
        return;
    };
    let Ok(store) = SignInStore::open(&global) else {
        return;
    };
    let Ok(state_key) = StateCredentialKey::load(home) else {
        return;
    };
    let sign_in_dm = |msg: super::SignInDirectMessage<'_>| {
        company_ports
            .send_sign_in_direct_message(home, env, msg, Timestamp::now())
            .map_err(|err| err.to_string())
    };
    for (state_digest, company_raw, person, server_raw) in candidates {
        match store.has_return(&state_digest) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(error) => {
                tracing::warn!(
                    target: "instrukt_runner::mcp",
                    event = "late_sign_in_peek_failed",
                    company = %company_raw,
                    server = %server_raw,
                    %error,
                );
                continue;
            }
        }
        let Ok(company) = ProjectSlug::parse(&company_raw) else {
            tracing::warn!(
                target: "instrukt_runner::mcp",
                event = "late_sign_in_deferred",
                company = %company_raw,
                server = %server_raw,
                reason = "invalid company slug",
            );
            continue;
        };
        let Ok(server_slug) = ProjectSlug::parse(&server_raw) else {
            tracing::warn!(
                target: "instrukt_runner::mcp",
                event = "late_sign_in_deferred",
                company = %company,
                server = %server_raw,
                reason = "invalid server slug",
            );
            continue;
        };
        let servers = match Configuration::load_company(home, &company)
            .and_then(|cfg| cfg.mcp_servers(LayerKind::Company))
        {
            Ok(servers) => servers,
            Err(error) => {
                tracing::warn!(
                    target: "instrukt_runner::mcp",
                    event = "late_sign_in_deferred",
                    company = %company,
                    server = %server_slug,
                    reason = "company configuration unavailable",
                    %error,
                );
                continue;
            }
        };
        let Some(server) = servers.get(&server_slug) else {
            tracing::warn!(
                target: "instrukt_runner::mcp",
                event = "late_sign_in_deferred",
                company = %company,
                server = %server_slug,
                reason = "server no longer declared",
            );
            continue;
        };
        let pending = {
            let mut db = match StateDb::open(home) {
                Ok(db) => db,
                Err(error) => {
                    tracing::warn!(
                        target: "instrukt_runner::mcp",
                        event = "late_sign_in_deferred",
                        company = %company,
                        server = %server_slug,
                        reason = "state database unavailable",
                        %error,
                    );
                    continue;
                }
            };
            let path = db.path().to_path_buf();
            match db.write::<_, StateDbError>(|tx| {
                PendingSignIn::load_existing(
                    tx,
                    &path,
                    &company_raw,
                    &person,
                    &server_raw,
                    &state_key,
                )
            }) {
                Ok(Some(Ok(pending)))
                    if pending.state_digest == state_digest && !pending.exchanging =>
                {
                    pending
                }
                Ok(Some(Err(error))) => {
                    tracing::warn!(
                        target: "instrukt_runner::mcp",
                        event = "late_sign_in_deferred",
                        company = %company,
                        server = %server_slug,
                        reason = "pending sign-in credential decryption failed",
                        %error,
                    );
                    continue;
                }
                Err(error) => {
                    tracing::warn!(
                        target: "instrukt_runner::mcp",
                        event = "late_sign_in_deferred",
                        company = %company,
                        server = %server_slug,
                        reason = "pending sign-in read failed",
                        %error,
                    );
                    continue;
                }
                _ => continue,
            }
        };
        if pending.resource != server.url {
            tracing::warn!(
                target: "instrukt_runner::mcp",
                event = "late_sign_in_deferred",
                company = %company,
                server = %server_slug,
                reason = "server resource url changed",
            );
            continue;
        }
        struct PendingReg {
            host_client: Option<String>,
            pinned_issuer: String,
            client_id: String,
            return_address: String,
            dcr_secret: Option<String>,
            secret_digest: Option<String>,
        }
        let reg_row: Option<PendingReg> = {
            let read = match StateRead::open(home) {
                Ok(Some(read)) => read,
                Ok(None) => continue,
                Err(error) => {
                    tracing::warn!(
                        target: "instrukt_runner::mcp",
                        event = "late_sign_in_deferred",
                        company = %company,
                        server = %server_slug,
                        reason = "state read unavailable",
                        %error,
                    );
                    continue;
                }
            };
            match read
                .conn()
                .query_row(
                    "SELECT host_client, issuer, client_id, return_address, client_secret, secret_digest
                     FROM mcp_registrations
                     WHERE return_id = ?1 AND retired_at IS NULL",
                    [&pending.return_id],
                    |r| {
                        Ok(PendingReg {
                            host_client: r.get(0)?,
                            pinned_issuer: r.get(1)?,
                            client_id: r.get(2)?,
                            return_address: r.get(3)?,
                            dcr_secret: r.get(4)?,
                            secret_digest: r.get(5)?,
                        })
                    },
                )
                .optional()
            {
                Ok(row) => row,
                Err(error) => {
                    tracing::warn!(
                        target: "instrukt_runner::mcp",
                        event = "late_sign_in_deferred",
                        company = %company,
                        server = %server_slug,
                        reason = "registration query failed",
                        %error,
                    );
                    continue;
                }
            }
        };
        let Some(PendingReg {
            host_client,
            pinned_issuer,
            client_id,
            return_address,
            dcr_secret,
            secret_digest,
        }) = reg_row
        else {
            tracing::warn!(
                target: "instrukt_runner::mcp",
                event = "late_sign_in_deferred",
                company = %company,
                server = %server_slug,
                reason = "registration missing or retired",
            );
            continue;
        };
        let auth = match discover_auth(
            &server.url,
            server.name.as_str(),
            "mcp.sign_in",
            Some(meter),
        ) {
            Ok(auth) => auth,
            Err(error) => {
                tracing::warn!(
                    target: "instrukt_runner::mcp",
                    event = "late_sign_in_deferred",
                    company = %company,
                    server = %server_slug,
                    reason = "authorization discovery failed",
                    %error,
                );
                continue;
            }
        };
        if !pinned_issuer.is_empty() && auth.issuer != pinned_issuer {
            tracing::warn!(
                target: "instrukt_runner::mcp",
                event = "late_sign_in_deferred",
                company = %company,
                server = %server_slug,
                reason = "discovered issuer does not match pinned registration issuer",
            );
            continue;
        }
        let sign_in_cfg = server.sign_in.clone().unwrap_or_default();
        let client_secret = if let Some(ref host_name) = host_client {
            let Ok(slug) = ProjectSlug::parse(host_name) else {
                tracing::warn!(
                    target: "instrukt_runner::mcp",
                    event = "late_sign_in_deferred",
                    company = %company,
                    server = %server_slug,
                    reason = "invalid host client slug",
                );
                continue;
            };
            let clients = match global.mcp_clients() {
                Ok(clients) => clients,
                Err(error) => {
                    tracing::warn!(
                        target: "instrukt_runner::mcp",
                        event = "late_sign_in_deferred",
                        company = %company,
                        server = %server_slug,
                        reason = "host client configuration unavailable",
                        %error,
                    );
                    continue;
                }
            };
            let Some(client) = clients.get(&slug) else {
                tracing::warn!(
                    target: "instrukt_runner::mcp",
                    event = "late_sign_in_deferred",
                    company = %company,
                    server = %server_slug,
                    reason = "host client no longer declared",
                );
                continue;
            };
            if client.issuer != pinned_issuer {
                tracing::warn!(
                    target: "instrukt_runner::mcp",
                    event = "late_sign_in_deferred",
                    company = %company,
                    server = %server_slug,
                    reason = "host client issuer changed",
                );
                continue;
            }
            let (id, secret) = match super::_registrations::host_credentials(home, client) {
                Ok(creds) => creds,
                Err(error) => {
                    tracing::warn!(
                        target: "instrukt_runner::mcp",
                        event = "late_sign_in_deferred",
                        company = %company,
                        server = %server_slug,
                        reason = "host client credentials unavailable",
                        %error,
                    );
                    continue;
                }
            };
            if id != client_id
                || secret.as_deref().map(|s| sha256_hex(s.as_bytes())) != secret_digest
            {
                tracing::warn!(
                    target: "instrukt_runner::mcp",
                    event = "late_sign_in_deferred",
                    company = %company,
                    server = %server_slug,
                    reason = "host client credentials rotated",
                );
                continue;
            }
            secret
        } else if let Some(ref local_client) = sign_in_cfg.client {
            match local_client
                .secret
                .as_deref()
                .map(|r| resolve_secret_from(home, &SecretSource::Company(company.clone()), r))
                .transpose()
            {
                Ok(secret) => secret,
                Err(error) => {
                    tracing::warn!(
                        target: "instrukt_runner::mcp",
                        event = "late_sign_in_deferred",
                        company = %company,
                        server = %server_slug,
                        reason = "company client secret unavailable",
                        %error,
                    );
                    continue;
                }
            }
        } else if let Some(ref raw) = dcr_secret {
            match state_key.decrypt(
                CredentialAad::McpRegistrationClientSecret {
                    return_id: &pending.return_id,
                },
                raw,
            ) {
                Ok(plain) => Some(plain),
                Err(error) => {
                    tracing::warn!(
                        target: "instrukt_runner::mcp",
                        event = "late_sign_in_deferred",
                        company = %company,
                        server = %server_slug,
                        reason = "dynamic registration secret decryption failed",
                        %error,
                    );
                    continue;
                }
            }
        } else {
            None
        };
        let entry = match store.claim(&state_digest) {
            Ok(Some(entry)) => entry,
            Ok(None) => continue,
            Err(error) => {
                tracing::warn!(
                    target: "instrukt_runner::mcp",
                    event = "late_sign_in_claim_failed",
                    company = %company,
                    server = %server_slug,
                    %error,
                );
                continue;
            }
        };
        let registration = Registration {
            return_id: pending.return_id.clone(),
            issuer: pinned_issuer,
            client_id,
            client_secret: client_secret.clone(),
            return_address,
            signed_return: None,
            scopes: None,
        };
        let login_key = LoginKey::new(&company, &person, server.name.as_str());
        let claimed = ClaimedReturn {
            login_key,
            target: OAuthTarget::from_mcp(server),
            auth: &auth,
            registration: &registration,
            client_secret: client_secret.as_deref(),
            sign_in_dm: &sign_in_dm,
        };
        if let Err(error) = complete_claimed_return(home, claimed, &pending, entry, None) {
            tracing::warn!(
                target: "instrukt_runner::mcp",
                event = "late_sign_in_completion_failed",
                company = %company,
                server = %server.name,
                %error,
            );
        }
    }
}

/// Target metadata shared by MCP server sign-ins and company inbox sign-ins
/// so both execute the exact same completion and renewal lifecycle.
#[derive(Clone, Copy)]
pub(super) struct OAuthTarget<'a> {
    pub(super) server_name: &'a str,
    pub(super) resource: &'a str,
    pub(super) company_account: Option<&'a str>,
    pub(super) identity: Option<&'a SignInIdentity>,
}

impl<'a> OAuthTarget<'a> {
    pub(super) fn from_mcp(server: &'a McpServer) -> Self {
        Self {
            server_name: server.name.as_str(),
            resource: server.url.as_str(),
            company_account: server.company_account(),
            identity: server.sign_in.as_ref().and_then(|s| s.identity.as_ref()),
        }
    }
}

/// Whose return is completed, and with which client.
#[derive(Clone, Copy)]
pub(super) struct ClaimedReturn<'a> {
    pub(super) login_key: LoginKey<'a>,
    pub(super) target: OAuthTarget<'a>,
    pub(super) auth: &'a DiscoveredAuth,
    pub(super) registration: &'a Registration,
    pub(super) client_secret: Option<&'a str>,
    pub(super) sign_in_dm: &'a dyn Fn(super::SignInDirectMessage<'_>) -> Result<(), String>,
}

pub(super) fn complete_claimed_return(
    home: &Home,
    claimed: ClaimedReturn<'_>,
    pending: &PendingSignIn,
    entry: SignInReturnEntry,
    fixed_now: Option<Timestamp>,
) -> Result<(Login, Vec<Login>), McpError> {
    let ClaimedReturn {
        login_key,
        target,
        auth,
        registration,
        client_secret,
        sign_in_dm,
    } = claimed;
    let person = login_key.person;
    // A link answers to the account it was made for, also after the declaration changed.
    let expected = if login_key.is_company_itself() {
        pending.account.as_deref().unwrap_or_default()
    } else {
        person
    };
    let state_digest = pending.state_digest.as_str();
    let now = fixed_now.unwrap_or_else(Timestamp::now);
    // An exchange that never finishes must not hold up the next sign-in for a day.
    let exchange_by = now
        .checked_add(jiff::SignedDuration::from_secs(EXCHANGE_LIFETIME_SECS))
        .unwrap_or(now);
    let claimed = {
        let mut db = StateDb::open(home)?;
        let path = db.path().to_path_buf();
        db.write::<_, StateDbError>(|tx| {
            if login_key.current_generation(tx, &path)? != pending.generation || !registration.active(tx, &path)? {
                return Ok(false);
            }
            if login_key.is_company_itself() && target.company_account != Some(expected) {
                tx.execute(
                    "UPDATE mcp_sign_ins SET state = 'cancelled', closed_at = ?2, code_verifier = NULL, nonce = NULL,
                            failure = 'the designated account changed after the link was made'
                     WHERE state_digest = ?1 AND state = 'open'",
                    params![state_digest, now.to_string()],
                )
                .map_err(StateDbError::sqlite(&path))?;
                return Ok(false);
            }
            let changed = tx
                .execute(
                    "UPDATE mcp_sign_ins SET state = 'exchanging', expires_at = MIN(expires_at, ?9)
                     WHERE state_digest = ?1 AND state = 'open' AND expires_at > ?2 AND company=?3 AND person=?4
                       AND server=?5 AND resource=?6 AND return_id=?7 AND generation=?8",
                    params![state_digest, now.to_string(),login_key.company,person,login_key.server,target.resource,registration.return_id,pending.generation,exchange_by.to_string()],
                )
                .map_err(StateDbError::sqlite(&path))?;
            Ok(changed > 0)
        })?
    };
    if !claimed {
        return Err(McpError::Server {
            server: target.server_name.to_owned(),
            cause: "sign-in expired or was no longer open when its return arrived".into(),
        });
    }

    let fail = |state_name: &str, msg: String| {
        if close_sign_in_failure(home, state_digest, state_name, &msg) {
            send_outcome_dm(
                login_key,
                pending,
                target.server_name,
                state_name,
                Some(&msg),
                sign_in_dm,
            );
        }
        McpError::Server {
            server: target.server_name.to_owned(),
            cause: msg,
        }
    };

    let (code, front_id_token) = match pending
        .check_claimed_return_envelope(&registration.return_id, &entry)
        .map_err(|cause| fail("failed", cause))?
    {
        ClaimedReturnAction::Declined(err_code) => {
            // Direct operator output carries only known categories. Company callers
            // and their private messages retain the provider's validated code.
            let err_code = match err_code.as_str() {
                "access_denied" => "access_denied",
                "temporarily_unavailable" => "temporarily_unavailable",
                _ if login_key.is_operator() => "authorization declined",
                code => code,
            };
            if close_sign_in_failure(home, state_digest, "declined", err_code) {
                send_outcome_dm(
                    login_key,
                    pending,
                    target.server_name,
                    "declined",
                    Some(err_code),
                    sign_in_dm,
                );
            }
            return Err(McpError::Server {
                server: target.server_name.to_owned(),
                cause: format!("authorization server declined sign-in: {err_code}"),
            });
        }
        ClaimedReturnAction::Proceed { code, id_token } => (code, id_token),
    };
    let Some(verifier) = pending.code_verifier.as_deref() else {
        return Err(fail("failed", "missing PKCE code_verifier".into()));
    };

    // Pre-exchange signed-return verification (when pinned to `signed_return`).
    let front_verified = pending
        .verify_pre_exchange_signed_return(
            &registration.client_id,
            &code,
            front_id_token.as_deref(),
            auth.counting(),
        )
        .map_err(|cause| fail("failed", cause))?;

    let token_response = exchange_code_via_rmcp(
        target.resource,
        auth,
        registration,
        client_secret,
        &pending.pin,
        state_digest,
        verifier,
        &code,
        entry.iss.as_deref(),
    )
    .map_err(|cause| fail("failed", cause))?;

    let now = fixed_now.unwrap_or_else(Timestamp::now);
    let parsed =
        parse_token_response(&token_response, now).map_err(|cause| fail("failed", cause))?;
    let access_token = parsed.access_token;
    let refresh_token = parsed.refresh_token;

    // `account` is who these tokens are known to belong to, not who was expected.
    let discard = |account: Option<&str>| {
        if login_key.shares_grant(home, &auth.issuer, account) {
            return;
        }
        revoke_direct(
            auth,
            &registration.client_id,
            client_secret,
            refresh_token.as_deref(),
            &access_token,
        );
    };
    let revoke_and_close = |state_name: &str, cause: String| {
        discard(None);
        fail(state_name, cause)
    };

    let post_id = match &front_verified {
        Some((front_id, jwks)) => pending
            .verify_post_exchange_id_token(
                &registration.client_id,
                parsed.id_token.as_deref(),
                front_id,
                jwks,
            )
            .map_err(|cause| revoke_and_close("failed", cause))?,
        None => None,
    };

    let (account, subject) = if login_key.is_operator() {
        if front_verified.is_some() && post_id.is_none() {
            return Err(revoke_and_close(
                "refused",
                "signed return requires a token endpoint ID token".into(),
            ));
        }
        (None, post_id.map(|verified| verified.sub))
    } else {
        let identity_cfg = target.identity;
        let (verified_email, subject) = match identity_cfg {
            Some(identity) => {
                let email = verify_declared_identity(identity, &access_token, auth)
                    .map_err(|c| fail("failed", c))?;
                (email, None)
            }
            None if front_verified.is_some() => {
                let token_id = post_id.ok_or_else(|| {
                    revoke_and_close(
                        "refused",
                        "token response omitted OpenID Connect id_token".into(),
                    )
                })?;
                verify_oidc_userinfo(auth, &token_id.sub, &access_token)
                    .map_err(|c| revoke_and_close("refused", c))?
            }
            None => {
                let id_token = parsed.id_token.as_deref().ok_or_else(|| {
                    revoke_and_close(
                        "refused",
                        "token response omitted OpenID Connect id_token".into(),
                    )
                })?;
                let verified = _id_token::verify_token_endpoint_sync(
                    id_token,
                    &auth.issuer,
                    &registration.client_id,
                    auth.jwks_uri(),
                    pending.nonce.as_deref(),
                    auth.counting(),
                )
                .map_err(|c| revoke_and_close("refused", c))?;
                verify_oidc_userinfo(auth, &verified.sub, &access_token)
                    .map_err(|c| revoke_and_close("refused", c))?
            }
        };

        let verified_email = verified_email.trim().to_lowercase();
        if verified_email != expected {
            discard(Some(&verified_email));
            return Err(fail(
                "refused",
                if login_key.is_company_itself() {
                    format!("the account that signed in is not {expected}")
                } else {
                    "sign-in account email did not match the speaker's email address".into()
                },
            ));
        }
        if login_key.is_company_itself() && parsed.expires_at.is_some() && refresh_token.is_none() {
            discard(Some(&verified_email));
            return Err(fail(
                "failed",
                "the login runs out and cannot be renewed: the authorization server granted no offline access".into(),
            ));
        }

        (Some(verified_email), subject)
    };

    let state_key = StateCredentialKey::load(home).map_err(|_| {
        revoke_and_close(
            "failed",
            "state key unavailable at sign-in completion".into(),
        )
    })?;
    let (encrypted_access_token, encrypted_refresh_token) =
        login_key.encrypt_login_tokens(&state_key, &access_token, refresh_token.as_deref())?;

    enum Settlement {
        Saved { notify_ask_again: bool },
        Expired,
        Cancelled,
    }
    let settlement = {
        let mut db = StateDb::open(home)?;
        let path = db.path().to_path_buf();
        db.write::<_, StateDbError>(|tx| {
            let settle_now = fixed_now.unwrap_or_else(Timestamp::now);
            let settle_now_str = settle_now.to_string();
            login_key.expire(tx, &path, settle_now, Some(state_digest))?;
            let state: Option<String> = tx.query_row(
                "SELECT state FROM mcp_sign_ins WHERE state_digest = ?1 AND generation = ?2",
                params![state_digest, pending.generation], |r| r.get(0),
            ).optional().map_err(StateDbError::sqlite(&path))?;
            if state.as_deref() == Some("expired") {
                return Ok(Settlement::Expired);
            }
            if state.as_deref() != Some("exchanging")
                || login_key.current_generation(tx, &path)? != pending.generation
                || !registration.active(tx, &path)? {
                return Ok(Settlement::Cancelled);
            }
            tx.execute(
                "INSERT INTO mcp_logins
                 (company, person, server, resource, subject, return_id, access_token, expires_at, checked, refresh_token, scopes, signed_in_at, renewed_at, renewing_until, account)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, ?9, ?10, ?11, NULL, NULL, ?12)
                 ON CONFLICT(company, person, server) DO UPDATE SET
                   resource = excluded.resource,
                   subject = excluded.subject,
                   return_id = excluded.return_id,
                   access_token = excluded.access_token,
                   expires_at = excluded.expires_at,
                   checked = 1,
                   refresh_token = excluded.refresh_token,
                   scopes = excluded.scopes,
                   signed_in_at = excluded.signed_in_at,
                   renewed_at = NULL,
                   renewing_until = NULL,
                   account = excluded.account",
                params![
                    login_key.company,
                    person,
                    target.server_name,
                    target.resource,
                    subject,
                    registration.return_id,
                    encrypted_access_token,
                    parsed.expires_at,
                    encrypted_refresh_token,
                    parsed.granted_scopes,
                    settle_now_str,
                    login_key.is_company_itself().then_some(expected),
                ],
            )
            .map_err(StateDbError::sqlite(&path))?;
            let active_waiters: i64 = tx
                .query_row(
                    "SELECT count(*) FROM mcp_sign_in_waiters WHERE state_digest = ?1 AND waiting_until > ?2",
                    params![state_digest, settle_now_str],
                    |r| r.get(0),
                )
                .map_err(StateDbError::sqlite(&path))?;
            tx.execute(
                "UPDATE mcp_sign_ins
                 SET state = 'completed', closed_at = ?1, code_verifier = NULL, nonce = NULL, failure = NULL
                 WHERE state_digest = ?2",
                params![settle_now_str, state_digest],
            )
            .map_err(StateDbError::sqlite(&path))?;
            Ok(Settlement::Saved {
                notify_ask_again: !login_key.is_operator() && active_waiters == 0,
            })
        })?
    };
    let cause = match settlement {
        Settlement::Saved { notify_ask_again } => {
            if notify_ask_again {
                send_outcome_dm(
                    login_key,
                    pending,
                    target.server_name,
                    "completed",
                    None,
                    sign_in_dm,
                );
            }
            return Ok(bearer_logins(target.server_name, access_token));
        }
        Settlement::Expired => "sign-in expired",
        Settlement::Cancelled => "sign-in was cancelled by a sign-out",
    };
    discard(account.as_deref());
    Err(login_key.error(cause))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn exchange_code_via_rmcp(
    server_url: &str,
    auth: &DiscoveredAuth,
    registration: &Registration,
    client_secret: Option<&str>,
    pin: &IssuerProofPin,
    csrf_key: &str,
    code_verifier: &str,
    code: &str,
    received_issuer: Option<&str>,
) -> Result<OAuthTokenResponse, String> {
    let mut manager = _discover::auth_manager(server_url, auth).map_err(|e| e.to_string())?;
    let state_store = InMemoryStateStore::new();
    let stored_state: StoredAuthorizationState = serde_json::from_value(json!({
        "pkce_verifier": code_verifier,
        "csrf_token": csrf_key,
        "expected_issuer": pin.issuer(),
        "require_issuer": pin.kind() == IssuerProofKind::NamedReturn,
        "created_at": u64::try_from(Timestamp::now().as_second()).unwrap_or(0),
        "requested_scopes": [],
    }))
    .map_err(|error| format!("failed to prepare PKCE authorization state: {error}"))?;
    manager.set_state_store(state_store.clone());
    manager
        .configure_client(oauth_client_config(registration, client_secret))
        .map_err(|error| {
            format!(
                "failed to configure OAuth client: {}",
                _http::sanitize_auth_error(&error)
            )
        })?;
    _http::run_async(server_url, async {
        state_store
            .save(csrf_key, stored_state)
            .await
            .map_err(|error| {
                format!(
                    "failed to store PKCE state: {}",
                    _http::sanitize_auth_error(&error)
                )
            })?;
        manager
            .exchange_code_for_token_with_issuer(code, csrf_key, received_issuer)
            .await
            .map_err(|error| {
                format!(
                    "token exchange failed: {}",
                    _http::sanitize_auth_error(&error)
                )
            })
    })
    .map_err(|e| e.to_string())?
}

fn verify_declared_identity(
    identity: &SignInIdentity,
    access_token: &str,
    auth: &DiscoveredAuth,
) -> Result<String, String> {
    let http_client = _http::client(
        &identity.url,
        Duration::from_secs(10),
        Duration::from_secs(20),
        false,
    )
    .map_err(|e| e.to_string())?;
    let (status, body_text) = _http::run_async(&identity.url, async {
        _http::get_json_text(
            &http_client,
            &identity.url,
            Some(access_token),
            auth.counting(),
        )
        .await
        .map_err(|e| format!("identity request failed: {e}"))
    })
    .map_err(|e| e.to_string())??;
    if status != 200 {
        return Err(format!("identity request returned HTTP {status}"));
    }
    let doc: Value =
        serde_json::from_str(&body_text).map_err(|_| "identity response is not JSON".to_owned())?;
    let mut current = &doc;
    for segment in identity.email_field.split('.') {
        current = current
            .get(segment)
            .ok_or_else(|| format!("identity response missing `{}`", identity.email_field))?;
    }
    current
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| {
            format!(
                "identity field `{}` is not a nonempty string",
                identity.email_field
            )
        })
}

pub(super) fn fetch_userinfo_json(
    userinfo_endpoint: &str,
    access_token: &str,
    auth: &DiscoveredAuth,
) -> Result<Value, String> {
    let http_client = _http::client(
        userinfo_endpoint,
        Duration::from_secs(10),
        Duration::from_secs(20),
        false,
    )
    .map_err(|e| e.to_string())?;
    let (status, text) = _http::run_async(userinfo_endpoint, async {
        _http::get_json_text(
            &http_client,
            userinfo_endpoint,
            Some(access_token),
            auth.counting(),
        )
        .await
        .map_err(|e| format!("UserInfo endpoint failed: {e}"))
    })
    .map_err(|e| e.to_string())??;
    if status != 200 {
        return Err(format!("UserInfo endpoint returned HTTP {status}"));
    }
    serde_json::from_str(&text).map_err(|_| "UserInfo response is not JSON".to_owned())
}

pub(super) fn verify_userinfo_claims(
    ui: &Value,
    expected_sub: Option<&str>,
) -> Result<String, String> {
    if let Some(sub) = expected_sub
        && ui.get("sub").and_then(Value::as_str) != Some(sub)
    {
        return Err("UserInfo `sub` does not match the recorded sign-in subject".into());
    }
    if ui.get("email_verified").and_then(Value::as_bool) != Some(true) {
        return Err("UserInfo `email_verified` is not true".into());
    }
    ui.get("email")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "UserInfo omitted `email`".to_owned())
}

fn verify_oidc_userinfo(
    auth: &DiscoveredAuth,
    expected_sub: &str,
    access_token: &str,
) -> Result<(String, Option<String>), String> {
    let userinfo_endpoint = auth
        .userinfo_endpoint()
        .ok_or_else(|| "OpenID Provider metadata omits userinfo_endpoint".to_owned())?;
    if !instrukt_core::config::mcp_address_admitted(userinfo_endpoint) {
        return Err("OIDC endpoint address is not admitted".into());
    }
    let ui = fetch_userinfo_json(userinfo_endpoint, access_token, auth)?;
    let email = verify_userinfo_claims(&ui, Some(expected_sub))?;
    Ok((email, Some(expected_sub.to_owned())))
}

/// Best-effort RFC 7009 revocation using `oauth2::basic::BasicClient` over the
/// gated `AdmittedOAuthHttpClient` (revokes `refresh_token` when present, else
/// `access_token`).
pub(super) fn revoke_direct(
    auth: &DiscoveredAuth,
    client_id: &str,
    client_secret: Option<&str>,
    refresh_token: Option<&str>,
    access_token: &str,
) {
    let Some(revocation_endpoint) = auth.revocation_endpoint() else {
        return;
    };
    if !instrukt_core::config::mcp_address_admitted(revocation_endpoint) {
        return;
    }
    let Ok(oauth_http) = _http::AdmittedOAuthHttpClient::new(
        revocation_endpoint,
        Duration::from_secs(5),
        Duration::from_secs(10),
    ) else {
        return;
    };
    let oauth_http = oauth_http.with_meter(auth.meter.clone(), &auth.service, &auth.caller);
    // `oauth2::Client::revoke_token` enforces an `https` scheme literally per
    // RFC 7009 §2; for already-admitted loopback `http://` endpoints (tests and
    // local development), let `oauth2` build the exact RFC 7009 request under
    // `https://` and restore the admitted loopback URI inside the HTTP adapter.
    let builder_url = match revocation_endpoint.strip_prefix("http://") {
        Some(rest) => format!("https://{rest}"),
        None => revocation_endpoint.to_owned(),
    };
    let Ok(revocation_url) = oauth2::RevocationUrl::new(builder_url) else {
        return;
    };
    let Ok(actual_uri) = revocation_endpoint.parse::<http::Uri>() else {
        return;
    };
    let methods = auth.token_endpoint_auth_methods();
    let use_post_secret = client_secret.is_some()
        && methods.iter().any(|m| m == "client_secret_post")
        && !methods.iter().any(|m| m == "client_secret_basic");
    let mut oauth_client =
        oauth2::basic::BasicClient::new(oauth2::ClientId::new(client_id.to_owned()))
            .set_revocation_url(revocation_url);
    if let Some(secret) = client_secret {
        oauth_client = oauth_client.set_client_secret(oauth2::ClientSecret::new(secret.to_owned()));
    }
    oauth_client = oauth_client.set_auth_type(if use_post_secret || client_secret.is_none() {
        oauth2::AuthType::RequestBody
    } else {
        oauth2::AuthType::BasicAuth
    });
    let token: oauth2::StandardRevocableToken = match refresh_token {
        Some(rt) => oauth2::RefreshToken::new(rt.to_owned()).into(),
        None => oauth2::AccessToken::new(access_token.to_owned()).into(),
    };
    let Ok(request) = oauth_client.revoke_token(token) else {
        return;
    };
    let oauth_http = std::sync::Arc::new(oauth_http);
    let _ = _http::run_async(revocation_endpoint, async move {
        let http_adapter = |mut req: oauth2::HttpRequest| {
            let uri = actual_uri.clone();
            let http_client = std::sync::Arc::clone(&oauth_http);
            async move {
                *req.uri_mut() = uri;
                http_client
                    .execute_http(req)
                    .await
                    .map_err(|err| std::io::Error::other(err.to_string()))
            }
        };
        let _ = request.request_async(&http_adapter).await;
    });
}

enum IdentityRecheckOutcome {
    Matched,
    Mismatch(String),
    RequestFailed(String),
}

fn recheck_renewed_identity(
    auth: &DiscoveredAuth,
    identity_cfg: Option<&SignInIdentity>,
    access_token: &str,
    expected_person: &str,
    expected_subject: Option<&str>,
) -> IdentityRecheckOutcome {
    if let Some(identity) = identity_cfg {
        return match verify_declared_identity(identity, access_token, auth) {
            Ok(email) if email.trim().to_lowercase() == expected_person => {
                IdentityRecheckOutcome::Matched
            }
            Ok(_) => IdentityRecheckOutcome::Mismatch(
                "renewed login email no longer matches the speaker's address".into(),
            ),
            Err(cause) => IdentityRecheckOutcome::RequestFailed(cause),
        };
    }

    let Some(userinfo_endpoint) = auth.userinfo_endpoint() else {
        return IdentityRecheckOutcome::RequestFailed(
            "authorization server omits `userinfo_endpoint`".into(),
        );
    };
    let ui = match fetch_userinfo_json(userinfo_endpoint, access_token, auth) {
        Ok(ui) => ui,
        Err(cause) => return IdentityRecheckOutcome::RequestFailed(cause),
    };
    match verify_userinfo_claims(&ui, expected_subject) {
        Ok(email) if email.to_lowercase() == expected_person => IdentityRecheckOutcome::Matched,
        Ok(_) => IdentityRecheckOutcome::Mismatch(
            "UserInfo `email` no longer matches the speaker's address".into(),
        ),
        Err(cause) => IdentityRecheckOutcome::Mismatch(cause),
    }
}

pub(super) enum RefreshOutcome {
    Refreshed(OAuthTokenResponse),
    Rejected,
    Failed(String),
}

pub(super) fn refresh_via_rmcp(
    server_url: &str,
    auth: &DiscoveredAuth,
    registration: &Registration,
    client_secret: Option<&str>,
    existing_access: &str,
    refresh_token: &str,
) -> RefreshOutcome {
    let mut manager = match _discover::auth_manager(server_url, auth) {
        Ok(m) => m,
        Err(error) => return RefreshOutcome::Failed(error.to_string()),
    };
    let cred_store = InMemoryCredentialStore::new();
    let seed_token: OAuthTokenResponse = match serde_json::from_value(json!({
        "access_token": existing_access,
        "token_type": "Bearer",
        "refresh_token": refresh_token,
    })) {
        Ok(token) => token,
        Err(error) => {
            return RefreshOutcome::Failed(format!(
                "failed to prepare refresh credentials: {error}"
            ));
        }
    };
    let stored = StoredCredentials::new(
        registration.client_id.clone(),
        Some(seed_token),
        Vec::new(),
        None,
    );
    manager.set_credential_store(cred_store.clone());
    if let Err(error) = manager.configure_client(oauth_client_config(registration, client_secret)) {
        return RefreshOutcome::Failed(format!(
            "failed to configure OAuth client: {}",
            _http::sanitize_auth_error(&error)
        ));
    }
    let result = _http::run_async(server_url, async {
        cred_store.save(stored).await?;
        manager.refresh_token().await
    });
    match result {
        Ok(Ok(token)) => RefreshOutcome::Refreshed(token),
        Ok(Err(AuthError::TokenRefreshRejected(_))) => RefreshOutcome::Rejected,
        Ok(Err(error)) => RefreshOutcome::Failed(_http::sanitize_auth_error(&error)),
        Err(error) => RefreshOutcome::Failed(error.to_string()),
    }
}

/// A lease is valid only for the observed generation, registration and ciphertext.
/// The holder can replace that ciphertext or release the lease, never a successor's.
pub(super) struct Renewal<'a> {
    pub(super) key: LoginKey<'a>,
    pub(super) home: &'a Home,
    pub(super) generation: i64,
    pub(super) target: OAuthTarget<'a>,
    pub(super) auth: &'a DiscoveredAuth,
    pub(super) registration: &'a Registration,
    pub(super) client_secret: Option<&'a str>,
    pub(super) rejected: Option<&'a str>,
    pub(super) spent: bool,
    pub(super) now: Option<Timestamp>,
}

pub(super) enum RenewalResult {
    Ready(CallLogin),
    Removed(i64),
}

impl Renewal<'_> {
    fn clock(&self) -> Timestamp {
        self.now.unwrap_or_else(Timestamp::now)
    }

    fn stale(&self) -> McpError {
        self.key.error("login changed while renewing")
    }

    fn claim(&self, cipher: &StateCredentialKey) -> Result<StoredLogin, McpError> {
        const LEASE_SECS: i64 = 90;
        let deadline = Instant::now() + Duration::from_secs(SIGN_IN_WAIT_SECS);
        let key = self.key;
        loop {
            if Instant::now() >= deadline {
                return Err(key.error("timed out waiting for an in-flight token renewal"));
            }
            let db = StateRead::open(self.home)?.ok_or_else(|| self.stale())?;
            if key.current_generation(db.conn(), db.path())? != self.generation {
                return Err(self.stale());
            }
            let raw = key
                .query_raw_login(db.conn(), db.path())?
                .ok_or_else(|| self.stale())?;
            drop(db);
            let mut row = key
                .decrypt_login(raw, cipher)
                .map_err(|error| key.credential_error(error))?;
            if row.return_id != self.registration.return_id || row.resource != self.target.resource
            {
                return Err(self.stale());
            }
            let now = self.clock();
            if cached_login_usable(
                &row.access_token,
                row.checked,
                row.expires_at.as_deref(),
                self.rejected,
                now,
            ) {
                row.renewing_until = None;
                return Ok(row);
            }
            if row
                .renewing_until
                .as_deref()
                .and_then(|v| v.parse::<Timestamp>().ok())
                .is_some_and(|until| until > now)
            {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            let until = now
                .checked_add(jiff::SignedDuration::from_secs(LEASE_SECS))
                .unwrap_or(now)
                .to_string();
            let mut db = StateDb::open(self.home)?;
            let path = db.path().to_path_buf();
            let acquired = db.write::<_, StateDbError>(|tx| {
                if key.current_generation(tx, &path)? != self.generation || !self.registration.active(tx, &path)? {
                    return Err(StateDbError::invalid(&path, "login or registration changed during renewal"));
                }
                let changed = tx.execute(
                    "UPDATE mcp_logins SET renewing_until=?1
                     WHERE company=?2 AND person=?3 AND server=?4 AND return_id=?5 AND access_token=?6
                       AND refresh_token IS ?7 AND checked=?8 AND renewing_until IS ?9",
                    params![until, key.company, key.person, key.server, row.return_id, row.raw_access_token,
                            row.raw_refresh_token, row.checked, row.renewing_until],
                ).map_err(StateDbError::sqlite(&path))?;
                Ok(changed == 1)
            })?;
            if acquired {
                row.renewing_until = Some(until);
                return Ok(row);
            }
        }
    }

    fn settle<T>(
        &self,
        row: &StoredLogin,
        update: impl FnOnce(&Connection, &Path) -> Result<T, StateDbError>,
    ) -> Result<T, McpError> {
        let key = self.key;
        let mut db = StateDb::open(self.home)?;
        let path = db.path().to_path_buf();
        db.write::<_, StateDbError>(|tx| {
            if key.current_generation(tx, &path)? != self.generation
                || !key.query_raw_login(tx, &path)?.is_some_and(|current| {
                    current.return_id == row.return_id
                        && current.raw_access_token == row.raw_access_token
                        && current.raw_refresh_token == row.raw_refresh_token
                        && current.renewing_until == row.renewing_until
                })
            {
                return Ok(None);
            }
            update(tx, &path).map(Some)
        })?
        .ok_or_else(|| self.stale())
    }

    fn release(&self, row: &StoredLogin, checked: bool) -> Result<(), McpError> {
        let key = self.key;
        self.settle(row, |tx, path| {
            tx.execute(
                "UPDATE mcp_logins SET renewing_until=NULL, checked=?4
                        WHERE company=?1 AND person=?2 AND server=?3",
                params![key.company, key.person, key.server, checked],
            )
            .map_err(StateDbError::sqlite(path))?;
            Ok(())
        })
    }

    fn remove(&self, row: &StoredLogin) -> Result<RenewalResult, McpError> {
        self.settle(row, |tx, path| {
            self.key.clear(tx, path, self.clock())?;
            self.key
                .current_generation(tx, path)
                .map(RenewalResult::Removed)
        })
    }

    /// Discard tokens this renewal obtained and cannot keep.
    fn discard(&self, refresh_token: Option<&str>, access_token: &str, account: Option<&str>) {
        if self.key.shares_grant(self.home, &self.auth.issuer, account) {
            return;
        }
        revoke_direct(
            self.auth,
            &self.registration.client_id,
            self.client_secret,
            refresh_token,
            access_token,
        );
    }

    pub(super) fn try_refresh_login(self) -> Result<RenewalResult, McpError> {
        let cipher = StateCredentialKey::load(self.home)
            .map_err(|error| self.key.credential_error(error))?;
        let mut row = self.claim(&cipher)?;
        let key = self.key;
        let ready = |access, renewed| {
            RenewalResult::Ready(key.ready(
                self.generation,
                &row.return_id,
                bearer_logins(self.target.server_name, access),
                renewed,
            ))
        };
        if row.renewing_until.is_none() {
            return Ok(ready(row.access_token, false));
        }
        let refresh = row.checked != 0
            || !is_token_fresh(row.expires_at.as_deref(), self.clock())
            || self.rejected == Some(row.access_token.as_str());
        if refresh {
            let Some(token) = row.refresh_token.as_deref() else {
                return self.remove(&row);
            };
            if self.spent {
                self.release(&row, row.checked != 0)?;
                return Err(key.error("server rejected the renewed login"));
            }
            let parsed = match refresh_via_rmcp(
                self.target.resource,
                self.auth,
                self.registration,
                self.client_secret,
                &row.access_token,
                token,
            ) {
                RefreshOutcome::Refreshed(response) => {
                    parse_token_response(&response, self.clock())
                }
                RefreshOutcome::Rejected => return self.remove(&row),
                RefreshOutcome::Failed(cause) => Err(cause),
            };
            let parsed = match parsed {
                Ok(value) => value,
                Err(cause) => {
                    self.release(&row, row.checked != 0)?;
                    return Err(key.error(&format!("token renewal failed: {cause}")));
                }
            };
            let access = parsed.access_token;
            let rotated = parsed.refresh_token.as_deref().unwrap_or(token);
            let (encrypted, renewal) =
                match key.encrypt_login_tokens(&cipher, &access, Some(rotated)) {
                    Ok(pair) => pair,
                    Err(error) => {
                        self.release(&row, row.checked != 0)?;
                        return Err(error.into());
                    }
                };
            let saved = self.settle(&row, |tx, path| {
                tx.execute(
                    "UPDATE mcp_logins SET access_token=?4, expires_at=?5, refresh_token=?6,
                     scopes=COALESCE(?7,scopes), renewed_at=?8, checked=?9,
                     renewing_until=CASE WHEN ?9 THEN NULL ELSE renewing_until END
                     WHERE company=?1 AND person=?2 AND server=?3",
                    params![
                        key.company,
                        key.person,
                        key.server,
                        encrypted,
                        parsed.expires_at,
                        renewal,
                        parsed.granted_scopes,
                        self.clock().to_string(),
                        key.is_operator()
                    ],
                )
                .map_err(StateDbError::sqlite(path))?;
                Ok(())
            });
            if let Err(error) = saved {
                if parsed.refresh_token.is_some() && rotated != token {
                    self.discard(Some(rotated), &access, row.account.as_deref());
                }
                return Err(error);
            }
            if key.is_operator() {
                if self.rejected == Some(access.as_str()) {
                    return Err(key.error("renewal returned the rejected login"));
                }
                return Ok(ready(access, true));
            }
            row.raw_access_token = encrypted;
            row.raw_refresh_token = renewal;
            row.access_token = access;
            row.refresh_token = Some(rotated.to_owned());
            row.checked = 0;
        }
        let identity = self.target.identity;
        match recheck_renewed_identity(
            self.auth,
            identity,
            &row.access_token,
            row.account.as_deref().unwrap_or_default(),
            row.subject.as_deref(),
        ) {
            IdentityRecheckOutcome::Matched => {
                self.release(&row, true)?;
                Ok(ready(row.access_token, refresh))
            }
            IdentityRecheckOutcome::Mismatch(cause) => {
                tracing::warn!(event="mcp_renewal_identity_mismatch",company=key.company,server=key.server,%cause);
                let result = self.remove(&row)?;
                // Who the renewed tokens belong to is no longer established.
                self.discard(row.refresh_token.as_deref(), &row.access_token, None);
                Ok(result)
            }
            IdentityRecheckOutcome::RequestFailed(cause) => {
                self.release(&row, false)?;
                Err(key.error(&format!("renewed login identity check failed: {cause}")))
            }
        }
    }
}
