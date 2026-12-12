//! OAuth 2.1 authorization-code sign-in (`speaker_login: sign-in`),
//! local-boundary ingress reachability check (`instrukt mcp check-ingress`),
//! and `instrukt mcp sign-out`.
//!
//! OAuth PKCE authorization URL construction, authorization-code token
//! exchange, RFC 9207 `iss` verification, and refresh-token renewal delegate
//! to `rmcp::transport::auth::AuthorizationManager`.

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
    CredentialAad, StateCredentialKey, StateDb, StateDbError, StateRead,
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
use super::_obo::SignInMode;
use super::_registrations::{
    DynamicRegistrationRequest, Registration, ensure_company_client_registration,
    ensure_dynamic_registration, ensure_host_client_registration, find_active_dynamic_registration,
    random_base64url_256, random_hex_128,
};
use super::_sign_in_store::{SignInReturnEntry, SignInStore};
use super::_tokens::{bearer_logins, cached_login_usable, is_token_fresh};
use super::{CallLogin, Consent, Login, McpError, ReadyLogin, Scrub, Speaker};

const SIGN_IN_WAIT_SECS: u64 = 90;
const SIGN_IN_LIFETIME_SECS: i64 = 600;
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// Result of `instrukt mcp check-ingress [--json]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IngressCheckReport {
    pub ok: bool,
    pub ingress_url: String,
    pub cluster_reachable: bool,
    pub callback_verified: bool,
}

struct RawStoredLogin {
    resource: String,
    subject: Option<String>,
    return_id: String,
    raw_access_token: String,
    expires_at: Option<String>,
    checked: i32,
    raw_refresh_token: Option<String>,
    renewing_until: Option<String>,
}

struct StoredLogin {
    resource: String,
    subject: Option<String>,
    return_id: String,
    access_token: String,
    raw_access_token: String,
    expires_at: Option<String>,
    checked: i32,
    refresh_token: Option<String>,
    raw_refresh_token: Option<String>,
    renewing_until: Option<String>,
}

/// The database key and both token contexts must identify the same login.
#[derive(Clone, Copy)]
struct LoginKey<'a> {
    company: &'a str,
    person: &'a str,
    server: &'a str,
}

impl<'a> LoginKey<'a> {
    fn new(company: &'a ProjectSlug, person: &'a str, server: &'a str) -> Self {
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

    fn current_generation(self, conn: &Connection, path: &Path) -> Result<i64, StateDbError> {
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

    fn query_raw_login(
        self,
        conn: &Connection,
        path: &Path,
    ) -> Result<Option<RawStoredLogin>, StateDbError> {
        conn.query_row(
            "SELECT resource, subject, return_id, access_token, expires_at, checked, refresh_token, renewing_until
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
                })
            },
        )
        .optional()
        .map_err(StateDbError::sqlite(path))
    }

    fn decrypt_login(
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

    fn encrypt_login_tokens(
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

/// Remove a speaker's signed-in login(s) and cancel open/exchanging sign-ins
/// for one server (or all servers of `company`), raising `mcp_generations` in
/// one transaction, followed by best-effort OAuth token revocation.
pub fn sign_out(
    home: &Home,
    company: &ProjectSlug,
    email: &str,
    server: Option<&ProjectSlug>,
    now: Timestamp,
    meter: Option<&instrukt_outside::CallMeter>,
) -> Result<usize, McpError> {
    let person = email.trim().to_lowercase();
    if person.is_empty() {
        return Err(McpError::Server {
            server: company.to_string(),
            cause: "an email address is required to sign out".into(),
        });
    }
    let now_str = now.to_string();
    let (affected, to_revoke) = {
        let mut db = StateDb::open(home)?;
        let path = db.path().to_path_buf();
        db.write::<_, StateDbError>(|tx| {
            let servers: Vec<String> = match server {
                Some(name) => vec![name.to_string()],
                None => {
                    let mut set = std::collections::BTreeSet::new();
                    for sql in [
                        "SELECT server FROM mcp_logins WHERE company = ?1 AND person = ?2",
                        "SELECT server FROM mcp_sign_ins WHERE company = ?1 AND person = ?2 AND state IN ('open', 'exchanging')",
                    ] {
                        let mut stmt = tx.prepare(sql).map_err(StateDbError::sqlite(&path))?;
                        let rows = stmt
                            .query_map(params![company.as_str(), person], |r| r.get::<_, String>(0))
                            .map_err(StateDbError::sqlite(&path))?;
                        for row in rows {
                            set.insert(row.map_err(StateDbError::sqlite(&path))?);
                        }
                    }
                    set.into_iter().collect()
                }
            };

            let mut revoke_list: Vec<(String, RawStoredLogin)> = Vec::new();
            let mut affected = 0usize;
            for srv in &servers {
                if let Some(login) = LoginKey::new(company, &person, srv).query_raw_login(tx, &path)? {
                    revoke_list.push((srv.clone(), login));
                }
                tx.execute(
                    "INSERT INTO mcp_generations (company, person, server, generation)
                     VALUES (?1, ?2, ?3, 1)
                     ON CONFLICT(company, person, server) DO UPDATE SET generation = generation + 1",
                    params![company.as_str(), person, srv],
                )
                .map_err(StateDbError::sqlite(&path))?;
                affected += tx
                    .execute(
                        "DELETE FROM mcp_logins WHERE company = ?1 AND person = ?2 AND server = ?3",
                        params![company.as_str(), person, srv],
                    )
                    .map_err(StateDbError::sqlite(&path))?;
                affected += tx
                    .execute(
                        "UPDATE mcp_sign_ins
                         SET state = 'cancelled', closed_at = ?4, code_verifier = NULL, nonce = NULL, link = NULL
                         WHERE company = ?1 AND person = ?2 AND server = ?3 AND state IN ('open', 'exchanging')",
                        params![company.as_str(), person, srv, now_str],
                    )
                    .map_err(StateDbError::sqlite(&path))?;
            }
            Ok((affected, revoke_list))
        })
        .map_err(McpError::State)?
    };

    if !to_revoke.is_empty() {
        match StateCredentialKey::load(home) {
            Ok(key) => {
                for (server_name, raw_item) in to_revoke {
                    match LoginKey::new(company, &person, &server_name)
                        .decrypt_login(raw_item, &key)
                    {
                        Ok(item) => best_effort_revoke_token(RevokeTokenRequest {
                            home,
                            company: Some(company),
                            server_name: &server_name,
                            caller: "mcp.sign-out",
                            resource: &item.resource,
                            return_id: &item.return_id,
                            refresh_token: item.refresh_token.as_deref(),
                            access_token: &item.access_token,
                            meter,
                        }),
                        Err(error) => {
                            tracing::warn!(
                                event = "mcp_sign_out_revocation_skipped",
                                company = %company,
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
                    company = %company,
                    reason = %error,
                    "skipping best-effort OAuth revocation because INSTRUKT_STATE_KEY could not be loaded"
                );
            }
        }
    }
    Ok(affected)
}

struct RevokeTokenRequest<'a> {
    home: &'a Home,
    company: Option<&'a ProjectSlug>,
    server_name: &'a str,
    caller: &'a str,
    resource: &'a str,
    return_id: &'a str,
    refresh_token: Option<&'a str>,
    access_token: &'a str,
    meter: Option<&'a instrukt_outside::CallMeter>,
}

fn best_effort_revoke_token(req: RevokeTokenRequest<'_>) {
    let RevokeTokenRequest {
        home,
        company,
        server_name,
        caller,
        resource,
        return_id,
        refresh_token,
        access_token,
        meter,
    } = req;
    let inspection = home.clone();
    let Ok(Some(read)) = StateRead::open(&inspection) else {
        return;
    };
    struct RevokeReg {
        host_client: Option<String>,
        server: Option<String>,
        issuer: String,
        client_id: String,
        dcr_secret: Option<String>,
    }
    let reg_row = read
        .conn()
        .query_row(
            "SELECT host_client, server, issuer, client_id, client_secret
             FROM mcp_registrations WHERE return_id = ?1",
            [return_id],
            |r| {
                Ok(RevokeReg {
                    host_client: r.get(0)?,
                    server: r.get(1)?,
                    issuer: r.get(2)?,
                    client_id: r.get(3)?,
                    dcr_secret: r.get(4)?,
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
    }) = reg_row
    else {
        return;
    };
    let Ok(auth) = discover_auth(resource, server_name, caller, meter) else {
        return;
    };
    if !pinned_issuer.is_empty() && auth.issuer != pinned_issuer {
        return;
    }

    let client_secret = if let Some(ref host_name) = host_client {
        ProjectSlug::parse(host_name).ok().and_then(|slug| {
            Configuration::load_global(&inspection)
                .ok()?
                .mcp_clients()
                .ok()?
                .get(&slug)?
                .secret
                .as_deref()
                .and_then(|r| resolve_secret_from(&inspection, &SecretSource::Machine, r).ok())
        })
    } else {
        let Some(company) = company else { return };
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
                    return;
                }
            },
        }
    };

    revoke_direct(
        &auth,
        &client_id,
        client_secret.as_deref(),
        refresh_token,
        access_token,
    );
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
fn start_oauth_authorization(
    server_url: &str,
    auth: &DiscoveredAuth,
    registration: &Registration,
    client_secret: Option<&str>,
    scopes: &[String],
    nonce: Option<&str>,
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

    if let Some(nonce) = nonce {
        auth_url.query_pairs_mut().append_pair("nonce", nonce);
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

pub(super) enum Owner<'a> {
    Operator,
    Company(&'a ProjectSlug, &'a Speaker),
}

/// A signed-in request must still belong to the same login at dispatch.
pub(super) struct Grant {
    company: String,
    person: String,
    server: String,
    generation: i64,
    return_id: String,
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

pub(super) fn cancel_redirect(
    conn: &Connection,
    path: &Path,
    return_id: &str,
    now: Timestamp,
) -> Result<(), StateDbError> {
    conn.execute("UPDATE mcp_sign_ins SET state='cancelled', closed_at=?1, code_verifier=NULL, nonce=NULL, link=NULL
        WHERE company=?2 AND person=?3 AND return_id=?4 AND state IN ('open','exchanging')",
        params![now.to_string(),OPERATOR.0,OPERATOR.1,return_id]).map_err(StateDbError::sqlite(path))?;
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

    fn error(self, cause: &str) -> McpError {
        McpError::Server {
            server: self.server.to_owned(),
            cause: cause.to_owned(),
        }
    }

    fn ready(
        self,
        generation: i64,
        return_id: &str,
        (header, logins): (Login, Vec<Login>),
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
            }),
        })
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

    fn expire(self, conn: &Connection, path: &Path, now: Timestamp) -> Result<(), StateDbError> {
        conn.execute("UPDATE mcp_sign_ins SET state='expired',closed_at=?1,code_verifier=NULL,nonce=NULL,link=NULL
            WHERE company=?2 AND person=?3 AND server=?4 AND (state='open' OR (?5 AND state='exchanging')) AND expires_at <= ?1",
            params![now.to_string(),self.company,self.person,self.server,self.is_operator()]).map_err(StateDbError::sqlite(path))?;
        if self.is_operator() {
            conn.execute("DELETE FROM mcp_sign_ins WHERE company=?1 AND person=?2 AND julianday(closed_at) <= julianday(?3)-1",
                params![self.company,self.person,now.to_string()]).map_err(StateDbError::sqlite(path))?;
        }
        Ok(())
    }
}

pub(super) struct ResolveSignInRequest<'a> {
    pub home: &'a Home,
    pub owner: Owner<'a>,
    pub server: &'a McpServer,
    pub mode: SignInMode,
    pub rejected_access_token: Option<&'a str>,
    pub now: Timestamp,
    pub meter: Option<&'a instrukt_outside::CallMeter>,
    pub caller: &'a str,
}

pub(super) fn resolve_sign_in_login(req: ResolveSignInRequest<'_>) -> Result<CallLogin, McpError> {
    let ResolveSignInRequest {
        home,
        owner,
        server,
        mode,
        rejected_access_token,
        now,
        meter,
        caller,
    } = req;
    let (company, speaker, person) = match owner {
        Owner::Operator => (None, None, String::new()),
        Owner::Company(company, speaker) => {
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
    let (generation, raw_cached) = if let Some(db) = StateRead::open(&inspection)? {
        (
            login_key.current_generation(db.conn(), db.path())?,
            login_key.query_raw_login(db.conn(), db.path())?,
        )
    } else {
        (0, None)
    };
    let cached = match raw_cached {
        Some(raw) => {
            let key = StateCredentialKey::load(&inspection)?;
            Some(login_key.decrypt_login(raw, &key)?)
        }
        None => None,
    };

    if let Some(ref row) = cached
        && row.resource == server.url
        && prechecked_reg
            .as_ref()
            .is_none_or(|reg| reg.return_id == row.return_id)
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
            bearer_logins(&server.name, row.access_token.clone()),
        ));
    }

    // Under ExistingOnly (--obo), short-circuit immediately when there is no
    // refreshable cached login for this resource and registration: zero
    // discovery, zero NATS/SignInStore, zero ingress.url, zero DCR, zero fallback.
    if mode == SignInMode::ExistingOnly {
        let can_refresh = cached.as_ref().is_some_and(|row| {
            row.resource == server.url
                && prechecked_reg
                    .as_ref()
                    .is_none_or(|reg| reg.return_id == row.return_id)
                && row.refresh_token.is_some()
        });
        if !can_refresh {
            return Err(McpError::OboMissingLogin {
                target: person.clone(),
                server: server.name.to_string(),
                company: login_key.company.to_owned(),
            });
        }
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

    // 4. Resolve ingress.url & the cluster NATS endpoint (Interactive mode only;
    //    ExistingOnly refresh needs neither ingress.url nor SignInStore).
    let interactive_store = match mode {
        SignInMode::Interactive => {
            let ingress_url = ingress_url_opt.clone().ok_or_else(|| McpError::Server {
                server: server.name.to_string(),
                cause: "global `ingress.url` must be configured for MCP sign-in".into(),
            })?;
            let store = SignInStore::open(&global).map_err(|error| McpError::Server {
                server: server.name.to_string(),
                cause: format!("the cluster NATS endpoint is unavailable for MCP sign-in: {error}"),
            })?;
            Some((ingress_url, store))
        }
        SignInMode::ExistingOnly => None,
    };

    // 5. Enforce issuer pinning BEFORE resolving client secret across all three client modes.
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
    } else if mode == SignInMode::ExistingOnly {
        let return_id = cached
            .as_ref()
            .map(|row| row.return_id.as_str())
            .ok_or_else(|| McpError::OboMissingLogin {
                target: person.clone(),
                server: server.name.to_string(),
                company: login_key.company.to_owned(),
            })?;
        let reg = find_active_dynamic_registration(
            home,
            require_company()?,
            &server.name,
            return_id,
            &auth.issuer,
        )?
        .ok_or_else(|| McpError::OboMissingLogin {
            target: person.clone(),
            server: server.name.to_string(),
            company: login_key.company.to_owned(),
        })?;
        let secret = reg.client_secret.clone();
        (reg, secret)
    } else {
        let ingress_url = interactive_store
            .as_ref()
            .map(|(url, _)| url.as_str())
            .ok_or_else(|| McpError::Server {
                server: server.name.to_string(),
                cause: "global `ingress.url` must be configured for MCP sign-in".into(),
            })?;
        let ask_signed_return = matches!(pre_plan, PreRegistrationPlan::AskDynamicSignedReturn(_));
        let reg = ensure_dynamic_registration(DynamicRegistrationRequest {
            home,
            company: require_company()?,
            server: &server.name,
            auth: &auth,
            ingress_url,
            ask_signed_return,
            has_cached_login: cached.is_some(),
            now,
        })?;
        let secret = reg.client_secret.clone();
        (reg, secret)
    };

    // 6. Handle existing cached login: remove+revoke if resource changed, or refresh.
    if let Some(ref row) = cached {
        if row.resource != server.url || row.return_id != registration.return_id {
            let mut db = StateDb::open(home)?;
            let path = db.path().to_path_buf();
            db.write::<_, StateDbError>(|tx| {
                let deleted = tx.execute(
                    "DELETE FROM mcp_logins WHERE company = ?1 AND person = ?2 AND server = ?3 AND resource = ?4 AND access_token=?5 AND return_id=?6",
                    params![login_key.company, person, server.name.as_str(), row.resource, row.raw_access_token, row.return_id],
                )
                .map_err(StateDbError::sqlite(&path))?;
                if deleted == 0 {
                    return Err(StateDbError::invalid(&path, "login changed during removal"));
                }
                Ok(())
            })?;
            drop(db);
            best_effort_revoke_token(RevokeTokenRequest {
                home,
                company,
                server_name: server.name.as_str(),
                caller,
                resource: &row.resource,
                return_id: &row.return_id,
                refresh_token: row.refresh_token.as_deref(),
                access_token: &row.access_token,
                meter,
            });
        } else if let Some(company) = company
            && let Some(renewed) = try_refresh_login(
                home,
                company,
                server,
                &person,
                &auth,
                &registration,
                client_secret.as_deref(),
                sign_in_cfg.identity.as_ref(),
                rejected_access_token,
            )?
        {
            return Ok(login_key.ready(generation, &registration.return_id, renewed));
        } else if company.is_none() {
            return Err(login_key.error("machine login requires renewal"));
        }
    }

    let Some((_ingress_url, store)) = interactive_store else {
        return Err(McpError::OboMissingLogin {
            target: person.clone(),
            server: server.name.to_string(),
            company: login_key.company.to_owned(),
        });
    };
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
    let (auth_link, state, code_verifier) = start_oauth_authorization(
        &server.url,
        &auth,
        &registration,
        client_secret.as_deref(),
        &scopes,
        nonce.as_deref(),
        is_signed_return,
    )?;
    let state_digest = sha256_hex(state.as_bytes());
    let waiter_id = random_hex_128()?;
    let expires_at = now
        .checked_add(jiff::SignedDuration::from_secs(SIGN_IN_LIFETIME_SECS))
        .unwrap_or(now);
    let waiting_until = now
        .checked_add(jiff::SignedDuration::from_secs(SIGN_IN_WAIT_SECS as i64))
        .unwrap_or(now);

    // Provision/load INSTRUKT_STATE_KEY and encrypt PKCE code_verifier outside state/writer.lock.
    let state_key = if login_key.has_pending(home)? {
        StateCredentialKey::load(home)?
    } else {
        StateCredentialKey::ensure(home)?
    };
    let encrypted_code_verifier = state_key.encrypt(
        CredentialAad::McpSignInCodeVerifier {
            state_digest: &state_digest,
        },
        &code_verifier,
    )?;

    let pending = {
        let mut db = StateDb::open(home)?;
        let path = db.path().to_path_buf();
        let outcome: Result<PendingSignIn, String> = db.write::<_, StateDbError>(|tx| {
            let current_gen = login_key.current_generation(tx, &path)?;
            if generation != current_gen || !registration.active(tx, &path)? {
                return Ok(Err("login or registration changed during sign-in".into()));
            }
            if login_key.is_operator() && login_key.query_raw_login(tx, &path)?.is_some() {
                return Ok(Err("another caller completed sign-in. Repeat the command".into()));
            }
            login_key.expire(tx, &path, Timestamp::now())?;
            let pending = match PendingSignIn::load_existing(
                tx,
                &path,
                login_key.company,
                login_key.person,
                login_key.server,
                &state_key,
            )? {
                Some(Ok(existing)) if login_key.is_operator() && (
                    existing.generation != generation || existing.resource != server.url ||
                    existing.return_id != registration.return_id || existing.pin != pin
                ) => {
                    tx.execute("UPDATE mcp_sign_ins SET state='cancelled', closed_at=?1, code_verifier=NULL,nonce=NULL,link=NULL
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
                        delivery: speaker.map(|s| (s, auth_link.as_str())),
                        code_verifier: &code_verifier,
                        encrypted_code_verifier: &encrypted_code_verifier,
                        nonce: nonce.as_deref(),
                        created_at: now,
                        expires_at,
                        pin,
                    },
                )?,
            };

            if speaker.is_none() {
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
        let login = complete_claimed_return(
            home,
            login_key,
            server,
            &auth,
            &registration,
            client_secret.as_deref(),
            None,
            &pending,
            entry,
        )?;
        return Ok(login_key.ready(generation, &registration.return_id, login));
    };

    // Company callers wait for a direct message and can share completion.
    let deadline = Instant::now() + Duration::from_secs(SIGN_IN_WAIT_SECS);
    let result = wait_and_complete(
        home,
        &store,
        company,
        server,
        &person,
        &auth,
        &registration,
        client_secret.as_deref(),
        sign_in_cfg.identity.as_ref(),
        &pending,
        deadline,
    );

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
    result.map(|login| login_key.ready(generation, &registration.return_id, login))
}

#[allow(clippy::too_many_arguments)]
fn wait_and_complete(
    home: &Home,
    store: &SignInStore,
    company: &ProjectSlug,
    server: &McpServer,
    person: &str,
    auth: &DiscoveredAuth,
    registration: &Registration,
    client_secret: Option<&str>,
    identity_cfg: Option<&SignInIdentity>,
    pending: &PendingSignIn,
    deadline: Instant,
) -> Result<(Login, Vec<Login>), McpError> {
    let login_key = LoginKey::new(company, person, server.name.as_str());
    loop {
        if let Ok(Some(entry)) = store.claim(&pending.state_digest) {
            return complete_claimed_return(
                home,
                login_key,
                server,
                auth,
                registration,
                client_secret,
                identity_cfg,
                pending,
                entry,
            );
        }

        let (status, completed_raw_token) = {
            let read = StateRead::open(home)?.ok_or_else(|| McpError::Server {
                server: server.name.to_string(),
                cause: "pending sign-in record disappeared".into(),
            })?;
            let status: Option<(String, Option<String>, Option<String>)> = read
                .conn()
                .query_row(
                    "SELECT state, failure, link_sent_at FROM mcp_sign_ins WHERE state_digest = ?1",
                    [pending.state_digest.as_str()],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()
                .map_err(StateDbError::sqlite(read.path()))?;
            let token = if status.as_ref().is_some_and(|(s, _, _)| s == "completed") {
                login_key
                    .query_raw_login(read.conn(), read.path())?
                    .map(|row| row.raw_access_token)
            } else {
                None
            };
            (status, token)
        };
        let Some((state, failure, link_sent_at)) = status else {
            return Err(McpError::Server {
                server: server.name.to_string(),
                cause: "pending sign-in record disappeared".into(),
            });
        };
        match state.as_str() {
            "completed" => {
                if let Some(raw_access) = completed_raw_token {
                    let key = StateCredentialKey::load(home)?;
                    let access_token = key.decrypt(login_key.access_aad(), &raw_access)?;
                    return Ok(bearer_logins(&server.name, access_token));
                }
            }
            "cancelled" => {
                return Err(McpError::Server {
                    server: server.name.to_string(),
                    cause: "sign-in was cancelled by a sign-out".into(),
                });
            }
            "declined" | "refused" | "failed" | "undelivered" | "expired" => {
                return Err(McpError::Server {
                    server: server.name.to_string(),
                    cause: format!("sign-in did not complete: {}", failure.unwrap_or(state)),
                });
            }
            _ if Instant::now() >= deadline => {
                let msg = if state == "exchanging" {
                    "sign-in is being completed; please ask again shortly"
                } else if link_sent_at.is_some() {
                    "sign-in is pending; a sign-in link was sent by direct message"
                } else {
                    "sign-in is pending; its sign-in link has not been delivered yet"
                };
                return Err(McpError::Server {
                    server: server.name.to_string(),
                    cause: msg.into(),
                });
            }
            _ => {}
        }

        std::thread::sleep(Duration::from_millis(100));
    }
}

fn close_sign_in_failure(home: &Home, state_digest: &str, state_name: &str, cause: &str) {
    if let Ok(mut db) = StateDb::open(home) {
        let path = db.path().to_path_buf();
        let _ = db.write::<_, StateDbError>(|tx| {
            tx.execute(
                "UPDATE mcp_sign_ins
                 SET state = ?1, failure = ?2, closed_at = ?3, code_verifier = NULL, nonce = NULL, link = NULL
                 WHERE state_digest = ?4 AND state = 'exchanging'",
                params![state_name, cause, Timestamp::now().to_string(), state_digest],
            )
            .map_err(StateDbError::sqlite(&path))?;
            Ok(())
        });
    }
}

struct ParsedTokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    granted_scopes: Option<String>,
    expires_at: Option<String>,
    id_token: Option<String>,
}

fn parse_token_response(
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

#[allow(clippy::too_many_arguments)]
fn complete_claimed_return(
    home: &Home,
    login_key: LoginKey<'_>,
    server: &McpServer,
    auth: &DiscoveredAuth,
    registration: &Registration,
    client_secret: Option<&str>,
    identity_cfg: Option<&SignInIdentity>,
    pending: &PendingSignIn,
    entry: SignInReturnEntry,
) -> Result<(Login, Vec<Login>), McpError> {
    let person = login_key.person;
    let state_digest = pending.state_digest.as_str();
    let claimed = {
        let mut db = StateDb::open(home)?;
        let path = db.path().to_path_buf();
        db.write::<_, StateDbError>(|tx| {
            if login_key.current_generation(tx, &path)? != pending.generation || !registration.active(tx, &path)? {
                return Ok(false);
            }
            let changed = tx
                .execute(
                    "UPDATE mcp_sign_ins SET state = 'exchanging'
                     WHERE state_digest = ?1 AND state = 'open' AND expires_at > ?2 AND company=?3 AND person=?4
                       AND server=?5 AND resource=?6 AND return_id=?7 AND generation=?8",
                    params![state_digest, Timestamp::now().to_string(),login_key.company,person,login_key.server,server.url,registration.return_id,pending.generation],
                )
                .map_err(StateDbError::sqlite(&path))?;
            Ok(changed > 0)
        })?
    };
    if !claimed {
        return Err(McpError::Server {
            server: server.name.to_string(),
            cause: "sign-in expired or was no longer open when its return arrived".into(),
        });
    }

    let fail = |state_name: &str, msg: String| {
        close_sign_in_failure(home, state_digest, state_name, &msg);
        McpError::Server {
            server: server.name.to_string(),
            cause: msg,
        }
    };

    let (code, front_id_token) = match pending
        .check_claimed_return_envelope(&registration.return_id, &entry)
        .map_err(|cause| fail("failed", cause))?
    {
        ClaimedReturnAction::Declined(err_code) => {
            close_sign_in_failure(home, state_digest, "declined", &err_code);
            return Err(McpError::Server {
                server: server.name.to_string(),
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
        &server.url,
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

    let now = Timestamp::now();
    let parsed =
        parse_token_response(&token_response, now).map_err(|cause| fail("failed", cause))?;
    let access_token = parsed.access_token;
    let refresh_token = parsed.refresh_token;

    let revoke_and_close = |state_name: &str, cause: String| {
        revoke_direct(
            auth,
            &registration.client_id,
            client_secret,
            refresh_token.as_deref(),
            &access_token,
        );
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

    let subject = if login_key.is_operator() {
        if front_verified.is_some() && post_id.is_none() {
            return Err(revoke_and_close(
                "refused",
                "signed return requires a token endpoint ID token".into(),
            ));
        }
        post_id.map(|verified| verified.sub)
    } else {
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

        if verified_email.trim().to_lowercase() != person {
            return Err(revoke_and_close(
                "refused",
                "sign-in account email did not match the speaker's email address".into(),
            ));
        }

        subject
    };

    let state_key = StateCredentialKey::load(home).map_err(|_| {
        revoke_and_close(
            "failed",
            "state key unavailable at sign-in completion".into(),
        )
    })?;
    let (encrypted_access_token, encrypted_refresh_token) =
        login_key.encrypt_login_tokens(&state_key, &access_token, refresh_token.as_deref())?;

    let now_str = now.to_string();
    let saved = {
        let mut db = StateDb::open(home)?;
        let path = db.path().to_path_buf();
        db.write::<_, StateDbError>(|tx| {
            let exchanging: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM mcp_sign_ins
                   WHERE state_digest = ?1 AND state = 'exchanging' AND generation = ?2 AND expires_at > ?3)",
                params![state_digest, pending.generation, Timestamp::now().to_string()], |r| r.get(0),
            ).map_err(StateDbError::sqlite(&path))?;
            if !exchanging || login_key.current_generation(tx, &path)? != pending.generation
                || !registration.active(tx, &path)? {
                return Ok(false);
            }
            tx.execute(
                "INSERT INTO mcp_logins
                 (company, person, server, resource, subject, return_id, access_token, expires_at, checked, refresh_token, scopes, signed_in_at, renewed_at, renewing_until)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, ?9, ?10, ?11, NULL, NULL)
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
                   renewing_until = NULL",
                params![
                    login_key.company,
                    person,
                    server.name.as_str(),
                    server.url,
                    subject,
                    registration.return_id,
                    encrypted_access_token,
                    parsed.expires_at,
                    encrypted_refresh_token,
                    parsed.granted_scopes,
                    now_str,
                ],
            )
            .map_err(StateDbError::sqlite(&path))?;
            let active_waiters: i64 = tx
                .query_row(
                    "SELECT count(*) FROM mcp_sign_in_waiters WHERE state_digest = ?1 AND waiting_until > ?2",
                    params![state_digest, now_str],
                    |r| r.get(0),
                )
                .map_err(StateDbError::sqlite(&path))?;
            let told_at = (!login_key.is_operator() && active_waiters > 0).then_some(now_str.as_str());
            tx.execute(
                "UPDATE mcp_sign_ins
                 SET state = 'completed', closed_at = ?1, told_at = COALESCE(told_at, ?2), code_verifier = NULL, nonce = NULL, link = NULL, failure = NULL
                 WHERE state_digest = ?3",
                params![now_str, told_at, state_digest],
            )
            .map_err(StateDbError::sqlite(&path))?;
            Ok(true)
        })?
    };
    if !saved {
        revoke_direct(
            auth,
            &registration.client_id,
            client_secret,
            refresh_token.as_deref(),
            &access_token,
        );
        return Err(McpError::Server {
            server: server.name.to_string(),
            cause: "sign-in was cancelled by a sign-out".into(),
        });
    }

    Ok(bearer_logins(&server.name, access_token))
}

#[allow(clippy::too_many_arguments)]
fn exchange_code_via_rmcp(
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

fn fetch_userinfo_json(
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

fn verify_userinfo_claims(ui: &Value, expected_sub: Option<&str>) -> Result<String, String> {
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
fn revoke_direct(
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

fn clear_renewal_lease(home: &Home, company: &ProjectSlug, person: &str, server: &str) {
    if let Ok(mut db) = StateDb::open(home) {
        let path = db.path().to_path_buf();
        if let Err(error) = db.write::<_, StateDbError>(|tx| {
            tx.execute(
                "UPDATE mcp_logins SET renewing_until = NULL
                 WHERE company = ?1 AND person = ?2 AND server = ?3",
                params![company.as_str(), person, server],
            )
            .map_err(StateDbError::sqlite(&path))?;
            Ok(())
        }) {
            tracing::warn!(event = "mcp_renewal_lease_clear_failed", company = %company, server, %error);
        }
    }
}

enum RefreshOutcome {
    Refreshed(OAuthTokenResponse),
    Rejected,
    Failed(String),
}

fn refresh_via_rmcp(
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

/// Single-flight OAuth 2.1 refresh-token renewal and identity re-check:
/// delegates the refresh-token grant to `rmcp::transport::auth::AuthorizationManager`
/// while coordinating cross-process callers through `mcp_logins.renewing_until`.
#[allow(clippy::too_many_arguments)]
fn try_refresh_login(
    home: &Home,
    company: &ProjectSlug,
    server: &McpServer,
    person: &str,
    auth: &DiscoveredAuth,
    registration: &Registration,
    client_secret: Option<&str>,
    identity_cfg: Option<&SignInIdentity>,
    failed_access_token: Option<&str>,
) -> Result<Option<(Login, Vec<Login>)>, McpError> {
    let login_key = LoginKey::new(company, person, server.name.as_str());
    let token_endpoint = auth.token_endpoint().ok_or_else(|| McpError::Server {
        server: server.name.to_string(),
        cause: "authorization server metadata omits `token_endpoint`".into(),
    })?;
    if !instrukt_core::config::mcp_address_admitted(token_endpoint) {
        return Err(McpError::Server {
            server: server.name.to_string(),
            cause: "token_endpoint must be https (or loopback http)".into(),
        });
    }

    // Pre-load INSTRUKT_STATE_KEY once outside locks so lease-loop decrypts and
    // renewal encrypts never perform secrets.env I/O under state/writer.lock.
    let state_key = StateCredentialKey::load(home)?;

    enum LeaseStep {
        AlreadyFresh(String),
        StartSignIn,
        Wait,
        Acquired {
            generation: i64,
            subject: Option<String>,
            access_token: String,
            raw_access_token: String,
            refresh_token: Option<String>,
            raw_refresh_token: Option<String>,
            needs_refresh: bool,
        },
    }

    const RENEWAL_LEASE_SECS: i64 = 90;
    let deadline = Instant::now() + Duration::from_secs(SIGN_IN_WAIT_SECS);
    let inspection = home.clone();
    let (
        generation,
        subject,
        existing_access,
        existing_raw_access,
        existing_refresh,
        existing_raw_refresh,
        needs_refresh,
    ) = loop {
        let now = Timestamp::now();
        let now_str = now.to_string();

        if let Some(read) = StateRead::open(&inspection)? {
            let peek = login_key.query_raw_login(read.conn(), read.path())?;
            drop(read);
            let Some(peek) = peek else {
                return Ok(None);
            };
            let peek = login_key.decrypt_login(peek, &state_key)?;
            if peek.resource != server.url || peek.return_id != registration.return_id {
                return Ok(None);
            }
            let still_bad = failed_access_token.is_some_and(|bad| bad == peek.access_token);
            if peek.checked != 0 && !still_bad && is_token_fresh(peek.expires_at.as_deref(), now) {
                return Ok(Some(bearer_logins(&server.name, peek.access_token)));
            }
            let lease_held = peek
                .renewing_until
                .as_deref()
                .and_then(|s| s.parse::<Timestamp>().ok())
                .is_some_and(|until| until > now);
            if lease_held {
                if Instant::now() >= deadline {
                    return Err(McpError::Server {
                        server: server.name.to_string(),
                        cause: "timed out waiting for an in-flight token renewal".into(),
                    });
                }
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
        }

        let lease_until = now
            .checked_add(jiff::SignedDuration::from_secs(RENEWAL_LEASE_SECS))
            .unwrap_or(now)
            .to_string();

        let step = {
            let mut db = StateDb::open(home)?;
            let path = db.path().to_path_buf();
            db.write::<_, StateDbError>(|tx| {
                let Some(raw_row) =
                    login_key.query_raw_login(tx, &path)?
                else {
                    return Ok(LeaseStep::StartSignIn);
                };
                let row = login_key.decrypt_login(raw_row, &state_key)?;
                if row.resource != server.url || row.return_id != registration.return_id {
                    return Ok(LeaseStep::StartSignIn);
                }
                let fresh = is_token_fresh(row.expires_at.as_deref(), now);
                let still_bad = failed_access_token.is_some_and(|bad| bad == row.access_token);
                if row.checked != 0 && !still_bad && fresh {
                    return Ok(LeaseStep::AlreadyFresh(row.access_token));
                }
                let lease_held = row
                    .renewing_until
                    .as_deref()
                    .and_then(|s| s.parse::<Timestamp>().ok())
                    .is_some_and(|until| until > now);
                if lease_held {
                    return Ok(LeaseStep::Wait);
                }
                let needs_refresh = row.checked != 0 || !fresh || still_bad;
                if needs_refresh && row.refresh_token.is_none() {
                    // CAS matches the exact stored ciphertext string.
                    tx.execute(
                        "DELETE FROM mcp_logins
                         WHERE company = ?1 AND person = ?2 AND server = ?3 AND return_id = ?4 AND access_token = ?5",
                        params![
                            company.as_str(),
                            person,
                            server.name.as_str(),
                            registration.return_id,
                            row.raw_access_token,
                        ],
                    )
                    .map_err(StateDbError::sqlite(&path))?;
                    return Ok(LeaseStep::StartSignIn);
                }

                let gen_val =
                    login_key.current_generation(tx, &path)?;
                let acquired = tx
                    .execute(
                        "UPDATE mcp_logins SET renewing_until = ?4
                         WHERE company = ?1 AND person = ?2 AND server = ?3 AND return_id = ?5
                           AND (renewing_until IS NULL OR renewing_until <= ?6)",
                        params![
                            company.as_str(),
                            person,
                            server.name.as_str(),
                            lease_until,
                            registration.return_id,
                            now_str,
                        ],
                    )
                    .map_err(StateDbError::sqlite(&path))?;
                if acquired == 0 {
                    return Ok(LeaseStep::Wait);
                }
                Ok(LeaseStep::Acquired {
                    generation: gen_val,
                    subject: row.subject,
                    access_token: row.access_token,
                    raw_access_token: row.raw_access_token,
                    refresh_token: row.refresh_token,
                    raw_refresh_token: row.raw_refresh_token,
                    needs_refresh,
                })
            })?
        };

        match step {
            LeaseStep::AlreadyFresh(tok) => return Ok(Some(bearer_logins(&server.name, tok))),
            LeaseStep::StartSignIn => return Ok(None),
            LeaseStep::Wait => {
                if Instant::now() >= deadline {
                    return Err(McpError::Server {
                        server: server.name.to_string(),
                        cause: "timed out waiting for an in-flight token renewal".into(),
                    });
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            LeaseStep::Acquired {
                generation,
                subject,
                access_token,
                raw_access_token,
                refresh_token,
                raw_refresh_token,
                needs_refresh,
            } => {
                break (
                    generation,
                    subject,
                    access_token,
                    raw_access_token,
                    refresh_token,
                    raw_refresh_token,
                    needs_refresh,
                );
            }
        }
    };

    let (candidate_access, candidate_raw_access, candidate_refresh) = if !needs_refresh {
        (existing_access, existing_raw_access, existing_refresh)
    } else {
        let (Some(refresh_token), Some(raw_refresh_token)) =
            (existing_refresh, existing_raw_refresh)
        else {
            clear_renewal_lease(home, company, person, server.name.as_str());
            return Ok(None);
        };
        let token_response = match refresh_via_rmcp(
            &server.url,
            auth,
            registration,
            client_secret,
            &existing_access,
            &refresh_token,
        ) {
            RefreshOutcome::Refreshed(resp) => resp,
            RefreshOutcome::Rejected => {
                let mut db = StateDb::open(home)?;
                let path = db.path().to_path_buf();
                db.write::<_, StateDbError>(|tx| {
                    // CAS matches the exact stored refresh-token ciphertext string.
                    let deleted = tx
                        .execute(
                            "DELETE FROM mcp_logins
                             WHERE company = ?1 AND person = ?2 AND server = ?3 AND return_id = ?4 AND refresh_token = ?5",
                            params![
                                company.as_str(),
                                person,
                                server.name.as_str(),
                                registration.return_id,
                                raw_refresh_token,
                            ],
                        )
                        .map_err(StateDbError::sqlite(&path))?;
                    if deleted == 0 {
                        tx.execute(
                            "UPDATE mcp_logins SET renewing_until = NULL
                             WHERE company = ?1 AND person = ?2 AND server = ?3",
                            params![company.as_str(), person, server.name.as_str()],
                        )
                        .map_err(StateDbError::sqlite(&path))?;
                    }
                    Ok(())
                })?;
                return Ok(None);
            }
            RefreshOutcome::Failed(cause) => {
                clear_renewal_lease(home, company, person, server.name.as_str());
                return Err(McpError::Server {
                    server: server.name.to_string(),
                    cause: format!("token renewal failed: {cause}"),
                });
            }
        };

        let now_done = Timestamp::now();
        let parsed = match parse_token_response(&token_response, now_done) {
            Ok(parsed) => parsed,
            Err(cause) => {
                clear_renewal_lease(home, company, person, server.name.as_str());
                return Err(McpError::Server {
                    server: server.name.to_string(),
                    cause: format!("token renewal failed: {cause}"),
                });
            }
        };
        let access_token = parsed.access_token;
        let new_refresh = parsed.refresh_token.unwrap_or(refresh_token);

        // Encrypt renewed credentials outside state/writer.lock.
        let (encrypted_access, encrypted_refresh) =
            login_key.encrypt_login_tokens(&state_key, &access_token, Some(&new_refresh))?;

        let saved = {
            let mut db = StateDb::open(home)?;
            let path = db.path().to_path_buf();
            db.write::<_, StateDbError>(|tx| {
                if login_key.current_generation(tx, &path)? != generation {
                    return Ok(false);
                }
                let updated = tx
                    .execute(
                        "UPDATE mcp_logins
                         SET access_token = ?4, expires_at = ?5, checked = 0, refresh_token = ?6,
                             scopes = COALESCE(?7, scopes), renewed_at = ?8
                         WHERE company = ?1 AND person = ?2 AND server = ?3 AND return_id = ?9",
                        params![
                            company.as_str(),
                            person,
                            server.name.as_str(),
                            encrypted_access,
                            parsed.expires_at,
                            encrypted_refresh,
                            parsed.granted_scopes,
                            now_done.to_string(),
                            registration.return_id,
                        ],
                    )
                    .map_err(StateDbError::sqlite(&path))?;
                Ok(updated == 1)
            })?
        };
        if !saved {
            clear_renewal_lease(home, company, person, server.name.as_str());
            revoke_direct(
                auth,
                &registration.client_id,
                client_secret,
                Some(&new_refresh),
                &access_token,
            );
            return Err(McpError::Server {
                server: server.name.to_string(),
                cause: "login was signed out while renewing".into(),
            });
        }
        (access_token, encrypted_access, Some(new_refresh))
    };

    match recheck_renewed_identity(
        auth,
        identity_cfg,
        &candidate_access,
        person,
        subject.as_deref(),
    ) {
        IdentityRecheckOutcome::Matched => {
            let promoted = {
                let mut db = StateDb::open(home)?;
                let path = db.path().to_path_buf();
                db.write::<_, StateDbError>(|tx| {
                    if login_key.current_generation(tx, &path)? != generation
                    {
                        return Ok(false);
                    }
                    // CAS matches the exact stored ciphertext string.
                    let updated = tx
                        .execute(
                            "UPDATE mcp_logins
                             SET checked = 1, renewing_until = NULL
                             WHERE company = ?1 AND person = ?2 AND server = ?3 AND return_id = ?4 AND access_token = ?5",
                            params![
                                company.as_str(),
                                person,
                                server.name.as_str(),
                                registration.return_id,
                                candidate_raw_access,
                            ],
                        )
                        .map_err(StateDbError::sqlite(&path))?;
                    Ok(updated == 1)
                })?
            };
            if !promoted {
                clear_renewal_lease(home, company, person, server.name.as_str());
                revoke_direct(
                    auth,
                    &registration.client_id,
                    client_secret,
                    candidate_refresh.as_deref(),
                    &candidate_access,
                );
                return Err(McpError::Server {
                    server: server.name.to_string(),
                    cause: "login was signed out while verifying renewed identity".into(),
                });
            }
            Ok(Some(bearer_logins(&server.name, candidate_access)))
        }
        IdentityRecheckOutcome::Mismatch(cause) => {
            tracing::warn!(event = "mcp_renewal_identity_mismatch", company = %company, server = %server.name, %cause);
            let mut db = StateDb::open(home)?;
            let path = db.path().to_path_buf();
            db.write::<_, StateDbError>(|tx| {
                if login_key.current_generation(tx, &path)? == generation {
                    tx.execute(
                        "DELETE FROM mcp_logins
                         WHERE company = ?1 AND person = ?2 AND server = ?3 AND return_id = ?4",
                        params![
                            company.as_str(),
                            person,
                            server.name.as_str(),
                            registration.return_id,
                        ],
                    )
                    .map_err(StateDbError::sqlite(&path))?;
                }
                Ok(())
            })?;
            drop(db);
            revoke_direct(
                auth,
                &registration.client_id,
                client_secret,
                candidate_refresh.as_deref(),
                &candidate_access,
            );
            Ok(None)
        }
        IdentityRecheckOutcome::RequestFailed(cause) => {
            clear_renewal_lease(home, company, person, server.name.as_str());
            Err(McpError::Server {
                server: server.name.to_string(),
                cause: format!("renewed login identity check failed: {cause}"),
            })
        }
    }
}
