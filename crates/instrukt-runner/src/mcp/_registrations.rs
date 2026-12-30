//! Durable OAuth client registrations (`mcp_registrations`):
//! - Host-level shared OAuth clients (`mcp_clients.<name>`, `company = NULL, server = NULL`)
//! - Company-local declared OAuth clients (`sign_in.client`)
//! - Dynamic Client Registration (RFC 7591) via `rmcp::transport::auth::AuthorizationManager`
//!
//! Secrets for declared clients are never persisted into SQLite (`client_secret`
//! stays NULL; only `secret_digest = SHA-256(secret)` is recorded to detect rotation).

use std::path::Path;
use std::time::Duration;

use base64::Engine as _;
use instrukt_core::config::{
    Configuration, LayerKind, McpClient, SecretSource, SignInClient, resolve_secret_from,
};
use instrukt_core::digest::sha256_hex;
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::machine;
use instrukt_core::state_db::rusqlite::{Connection, OptionalExtension, Transaction, params};
use instrukt_core::state_db::{
    CredentialAad, StateCredentialKey, StateDb, StateDbError, StateRead,
};
use jiff::Timestamp;
use ring::rand::{SecureRandom, SystemRandom};
use serde::Serialize;
use serde_json::{Value, json};

use super::_discover::{self, DiscoveredAuth};
use super::_http;
use super::McpError;

/// Public view of one reusable host-level OAuth client (`instrukt mcp clients`).
/// Never carries secret material.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HostClientView {
    pub name: String,
    pub issuer: String,
    pub initialized: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub return_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub return_address: Option<String>,
    pub has_secret: bool,
}

/// Read-only registration hint for `instrukt mcp list` (never reads secrets or writes DB).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerRegistrationHint {
    Initialized {
        client_id: String,
        return_address: Option<String>,
    },
    Uninitialized {
        message: String,
    },
}

/// Active registration row loaded from `mcp_registrations`.
#[derive(Debug, Clone)]
pub(crate) struct Registration {
    pub return_id: String,
    pub issuer: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub return_address: String,
    /// For dynamic registrations: `Some(true)` when RFC 7591 registration
    /// confirmed `code id_token` + `implicit`, `Some(false)` when asked and
    /// not granted, `None` for non-asking dynamic or declared registrations.
    pub signed_return: Option<bool>,
    /// For dynamic registrations: space-joined configured `sign_in.scopes` sent
    /// at registration, or `None` when no scopes were configured or for
    /// declared registrations.
    pub scopes: Option<String>,
}

impl Registration {
    pub(super) fn active(&self, conn: &Connection, path: &Path) -> Result<bool, StateDbError> {
        conn.query_row("SELECT EXISTS(SELECT 1 FROM mcp_registrations
            WHERE return_id=?1 AND retired_at IS NULL AND return_address=?2 AND issuer=?3 AND client_id=?4)",
            params![self.return_id,self.return_address,self.issuer,self.client_id], |r|r.get(0)).map_err(StateDbError::sqlite(path))
    }
}

struct StoredDeclaredRow {
    return_id: String,
    issuer: String,
    client_id: String,
    secret_digest: Option<String>,
    return_address: String,
}

/// 32 lowercase hex characters from 128 cryptographically random bits.
pub(crate) fn random_hex_128() -> Result<String, McpError> {
    machine::random_hex(16).map_err(|_| McpError::Server {
        server: "random".into(),
        cause: "secure random source unavailable".into(),
    })
}

/// Base64url (unpadded) encoding of 256 cryptographically random bits.
pub(crate) fn random_base64url_256() -> Result<String, McpError> {
    let mut bytes = [0u8; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| McpError::Server {
            server: "random".into(),
            cause: "secure random source unavailable".into(),
        })?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))
}

pub(crate) fn return_address_for(ingress_url: Option<&str>, return_id: &str) -> String {
    match ingress_url {
        Some(base) => format!(
            "{}/hooks/inbound/sign-in/{return_id}",
            base.trim_end_matches('/')
        ),
        None => format!("/hooks/inbound/sign-in/{return_id}"),
    }
}

fn query_host_row(
    conn: &Connection,
    path: &Path,
    name: &str,
) -> Result<Option<StoredDeclaredRow>, StateDbError> {
    conn.query_row(
        "SELECT return_id, issuer, client_id, secret_digest, return_address
         FROM mcp_registrations
         WHERE host_client = ?1 AND company IS NULL AND server IS NULL AND retired_at IS NULL
         LIMIT 1",
        [name],
        |r| {
            Ok(StoredDeclaredRow {
                return_id: r.get(0)?,
                issuer: r.get(1)?,
                client_id: r.get(2)?,
                secret_digest: r.get(3)?,
                return_address: r.get(4)?,
            })
        },
    )
    .optional()
    .map_err(StateDbError::sqlite(path))
}

fn query_company_row(
    conn: &Connection,
    path: &Path,
    company: &str,
    server: &str,
) -> Result<Option<StoredDeclaredRow>, StateDbError> {
    conn.query_row(
        "SELECT return_id, issuer, client_id, secret_digest, return_address
         FROM mcp_registrations
         WHERE company = ?1 AND server = ?2 AND host_client IS NULL AND declared = 1 AND retired_at IS NULL
         LIMIT 1",
        params![company, server],
        |r| {
            Ok(StoredDeclaredRow {
                return_id: r.get(0)?,
                issuer: r.get(1)?,
                client_id: r.get(2)?,
                secret_digest: r.get(3)?,
                return_address: r.get(4)?,
            })
        },
    )
    .optional()
    .map_err(StateDbError::sqlite(path))
}

fn declared_to_registration(row: StoredDeclaredRow, ingress_url: Option<&str>) -> Registration {
    let return_address = ingress_url
        .map(|base| return_address_for(Some(base), &row.return_id))
        .unwrap_or(row.return_address);
    Registration {
        return_id: row.return_id,
        issuer: row.issuer,
        client_id: row.client_id,
        client_secret: None,
        return_address,
        signed_return: None,
        scopes: None,
    }
}

/// List all global `mcp_clients.<name>` entries with their pinned issuers,
/// non-secret client IDs, and stable shared return addresses. Never discloses any secret.
pub fn list_host_clients(home: &Home, now: Timestamp) -> Result<Vec<HostClientView>, McpError> {
    let inspection = home.clone();
    let global = Configuration::load_global(&inspection)?;
    let declared = global.mcp_clients()?;
    let ingress_url = global.ingress_url()?;
    let mut out = Vec::new();
    for (name, client) in declared {
        let reg =
            ensure_host_client_registration(home, &name, &client, ingress_url.as_deref(), now)?;
        let return_address = ingress_url
            .as_deref()
            .map(|base| return_address_for(Some(base), &reg.return_id));
        out.push(HostClientView {
            name: name.to_string(),
            issuer: client.issuer,
            initialized: true,
            client_id: Some(reg.client_id),
            description: client.description,
            return_id: Some(reg.return_id),
            return_address,
            has_secret: client.secret.is_some(),
        });
    }
    Ok(out)
}

/// List company-declared `mcp.<server>.sign_in.client` registrations for `company`.
pub fn list_company_clients(
    home: &Home,
    company: &ProjectSlug,
    now: Timestamp,
) -> Result<Vec<HostClientView>, McpError> {
    let inspection = home.clone();
    let global = Configuration::load_global(&inspection)?;
    let ingress_url = global.ingress_url()?;
    let company_cfg = Configuration::load_company(&inspection, company)?;
    let servers = company_cfg.mcp_servers(LayerKind::Company)?;
    let mut out = Vec::new();
    for (name, server) in servers {
        let Some(local_client) = server.sign_in.as_ref().and_then(|s| s.client.as_ref()) else {
            continue;
        };
        let reg = ensure_company_client_registration(
            home,
            company,
            &name,
            local_client,
            "",
            ingress_url.as_deref(),
            now,
        )?;
        let return_address = ingress_url
            .as_deref()
            .map(|base| return_address_for(Some(base), &reg.return_id));
        out.push(HostClientView {
            name: name.to_string(),
            issuer: reg.issuer,
            initialized: true,
            client_id: Some(reg.client_id),
            description: Some(server.description),
            return_id: Some(reg.return_id),
            return_address,
            has_secret: local_client.secret.is_some(),
        });
    }
    Ok(out)
}

pub(super) fn host_credentials(
    home: &Home,
    client: &McpClient,
) -> Result<(String, Option<String>), McpError> {
    let id = resolve_secret_from(home, &SecretSource::Machine, &client.id)?;
    let secret = client
        .secret
        .as_deref()
        .map(|reference| resolve_secret_from(home, &SecretSource::Machine, reference))
        .transpose()?;
    Ok((id, secret))
}

/// Ensure a single stable host-scoped registration row exists for `mcp_clients.<name>`.
pub(crate) fn ensure_host_client_registration(
    home: &Home,
    name: &ProjectSlug,
    client: &McpClient,
    ingress_url: Option<&str>,
    now: Timestamp,
) -> Result<Registration, McpError> {
    let (client_id, secret) = host_credentials(home, client)?;
    let secret_digest = secret.as_deref().map(|v| sha256_hex(v.as_bytes()));

    if let Some(read) = StateRead::open(&home.opened(instrukt_core::home::Opening::Quiet))?
        && let Some(row) = query_host_row(read.conn(), read.path(), name.as_str())?
    {
        let desired_addr = return_address_for(ingress_url, &row.return_id);
        let addr_ok = ingress_url.is_none() || row.return_address == desired_addr;
        if row.issuer == client.issuer
            && row.client_id == client_id
            && row.secret_digest == secret_digest
            && addr_ok
        {
            return Ok(declared_to_registration(row, None));
        }
    }

    let fresh_return_id = random_hex_128()?;
    let mut db = StateDb::open(home)?;
    let path = db.path().to_path_buf();
    db.write::<_, StateDbError>(|tx| {
        if let Some(row) = query_host_row(tx, &path, name.as_str())? {
            if row.issuer == client.issuer
                && row.client_id == client_id
                && row.secret_digest == secret_digest
            {
                let desired_addr = return_address_for(ingress_url, &row.return_id);
                if ingress_url.is_some() && row.return_address != desired_addr {
                    super::_oauth::cancel_redirect(tx,&path,&row.return_id,now)?;
                    tx.execute(
                        "UPDATE mcp_registrations SET return_address = ?1 WHERE return_id = ?2",
                        params![desired_addr, row.return_id],
                    )
                    .map_err(StateDbError::sqlite(&path))?;
                }
                return Ok(declared_to_registration(row, ingress_url));
            }
            retire_registration(tx, &path, &row.return_id, now)?;
            prune_retired_host_clients(tx, &path)?;
        }

        let return_address = return_address_for(ingress_url, &fresh_return_id);
        tx.execute(
            "INSERT INTO mcp_registrations
             (return_id, company, server, host_client, issuer, declared, client_id, client_secret, secret_digest, return_address, registered_at, retired_at)
             VALUES (?1, NULL, NULL, ?2, ?3, 1, ?4, NULL, ?5, ?6, ?7, NULL)",
            params![
                fresh_return_id,
                name.as_str(),
                client.issuer,
                client_id,
                secret_digest,
                return_address,
                now.to_string(),
            ],
        )
        .map_err(StateDbError::sqlite(&path))?;

        Ok(Registration {
            return_id: fresh_return_id,
            issuer: client.issuer.clone(),
            client_id,
            client_secret: None,
            return_address,
            signed_return: None,
            scopes: None,
        })
    })
    .map_err(McpError::State)
}

/// Ensure a company-scoped declared client registration (`sign_in.client`), pinned to
/// the authorization server `issuer` once established.
pub(crate) fn ensure_company_client_registration(
    home: &Home,
    company: &ProjectSlug,
    server: &ProjectSlug,
    client: &SignInClient,
    issuer: &str,
    ingress_url: Option<&str>,
    now: Timestamp,
) -> Result<Registration, McpError> {
    ensure_company_client_registration_named(
        home,
        company,
        server.as_str(),
        client,
        issuer,
        ingress_url,
        now,
    )
}

/// Ensure a company-scoped declared client registration for an arbitrary
/// runner-owned namespace key (e.g. a server slug or reserved `inbox:<key>`).
pub(super) fn ensure_company_client_registration_named(
    home: &Home,
    company: &ProjectSlug,
    server: &str,
    client: &SignInClient,
    issuer: &str,
    ingress_url: Option<&str>,
    now: Timestamp,
) -> Result<Registration, McpError> {
    let source = SecretSource::Company(company.clone());
    let client_id = resolve_secret_from(home, &source, &client.id)?;
    let secret_digest = client
        .secret
        .as_deref()
        .map(|r| resolve_secret_from(home, &source, r).map(|v| sha256_hex(v.as_bytes())))
        .transpose()?;

    if let Some(read) = StateRead::open(&home.opened(instrukt_core::home::Opening::Quiet))?
        && let Some(row) = query_company_row(read.conn(), read.path(), company.as_str(), server)?
        && row.client_id == client_id
        && row.secret_digest == secret_digest
    {
        if !row.issuer.is_empty() && !issuer.is_empty() && row.issuer != issuer {
            return Err(McpError::Server {
                server: server.to_owned(),
                cause: format!(
                    "discovered authorization server `{issuer}` does not match declared client's pinned issuer `{}`; restore `url` to the pinned authorization server or rotate `sign_in.client` credentials as the local operator to rebind",
                    row.issuer
                ),
            });
        }
        let desired_addr = return_address_for(ingress_url, &row.return_id);
        let addr_ok = ingress_url.is_none() || row.return_address == desired_addr;
        let issuer_ok = issuer.is_empty() || row.issuer == issuer;
        if addr_ok && issuer_ok {
            return Ok(declared_to_registration(row, None));
        }
    }

    let fresh_return_id = random_hex_128()?;
    let mut db = StateDb::open(home)?;
    let path = db.path().to_path_buf();
    let result: Result<Result<Registration, String>, StateDbError> = db.write(|tx| {
        if let Some(row) = query_company_row(tx, &path, company.as_str(), server)? {
            if row.client_id == client_id && row.secret_digest == secret_digest {
                if !row.issuer.is_empty() && !issuer.is_empty() && row.issuer != issuer {
                    return Ok(Err(format!(
                        "discovered authorization server `{issuer}` does not match declared client's pinned issuer `{}`; restore `url` to the pinned authorization server or rotate `sign_in.client` credentials as the local operator to rebind",
                        row.issuer
                    )));
                }
                let desired_addr = return_address_for(ingress_url, &row.return_id);
                let final_issuer = if issuer.is_empty() {
                    row.issuer.clone()
                } else {
                    issuer.to_owned()
                };
                let addr_changed = ingress_url.is_some() && row.return_address != desired_addr;
                let issuer_changed = row.issuer != final_issuer;
                if addr_changed || issuer_changed {
                    let stored_addr = if ingress_url.is_some() {
                        &desired_addr
                    } else {
                        &row.return_address
                    };
                    tx.execute(
                        "UPDATE mcp_registrations SET return_address = ?1, issuer = ?2 WHERE return_id = ?3",
                        params![stored_addr, final_issuer, row.return_id],
                    )
                    .map_err(StateDbError::sqlite(&path))?;
                }
                let mut reg = declared_to_registration(row, ingress_url);
                reg.issuer = final_issuer;
                return Ok(Ok(reg));
            }
            retire_registration(tx, &path, &row.return_id, now)?;
        }

        let return_address = return_address_for(ingress_url, &fresh_return_id);
        tx.execute(
            "INSERT INTO mcp_registrations
             (return_id, company, server, host_client, issuer, declared, client_id, client_secret, secret_digest, return_address, registered_at, retired_at)
             VALUES (?1, ?2, ?3, NULL, ?4, 1, ?5, NULL, ?6, ?7, ?8, NULL)",
            params![
                fresh_return_id,
                company.as_str(),
                server,
                issuer,
                client_id,
                secret_digest,
                return_address,
                now.to_string(),
            ],
        )
        .map_err(StateDbError::sqlite(&path))?;

        Ok(Ok(Registration {
            return_id: fresh_return_id,
            issuer: issuer.to_owned(),
            client_id,
            client_secret: None,
            return_address,
            signed_return: None,
            scopes: None,
        }))
    });
    match result.map_err(McpError::State)? {
        Ok(reg) => Ok(reg),
        Err(cause) => Err(McpError::Server {
            server: server.to_owned(),
            cause,
        }),
    }
}

#[derive(Debug, PartialEq, Eq)]
struct ParsedDcrRegistration {
    client_id: String,
    client_secret: Option<String>,
    signed_return: bool,
}

fn parse_dcr_response(
    status: u16,
    body: &str,
    return_address: &str,
) -> Result<ParsedDcrRegistration, String> {
    if status != 200 && status != 201 {
        return Err(format!(
            "dynamic client registration endpoint returned HTTP {status}"
        ));
    }
    let doc: Value = serde_json::from_str(body)
        .map_err(|_| "dynamic client registration response is not valid JSON".to_owned())?;
    let Some(obj) = doc.as_object() else {
        return Err("dynamic client registration response must be a JSON object".into());
    };
    let client_id = obj
        .get("client_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "dynamic client registration response omitted `client_id`".to_owned())?;
    let client_secret = obj
        .get("client_secret")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    if let Some(redirect_uris_val) = obj.get("redirect_uris") {
        let Some(uris) = redirect_uris_val.as_array() else {
            return Err("dynamic client registration returned non-array `redirect_uris`".into());
        };
        if !uris.iter().any(|v| v.as_str() == Some(return_address)) {
            return Err(
                "dynamic client registration did not confirm the requested redirect URI".into(),
            );
        }
    }

    let grant_types = match obj.get("grant_types") {
        Some(val) => {
            let Some(arr) = val.as_array() else {
                return Err("dynamic client registration returned non-array `grant_types`".into());
            };
            let list: Vec<&str> = arr.iter().filter_map(Value::as_str).collect();
            if !list.contains(&"authorization_code") {
                return Err(
                    "dynamic client registration did not grant `authorization_code`".into(),
                );
            }
            Some(list)
        }
        None => None,
    };

    let response_types = match obj.get("response_types") {
        Some(val) => {
            let Some(arr) = val.as_array() else {
                return Err(
                    "dynamic client registration returned non-array `response_types`".into(),
                );
            };
            let list: Vec<&str> = arr.iter().filter_map(Value::as_str).collect();
            if !list
                .iter()
                .any(|rt| *rt == "code" || _discover::is_code_id_token_response_type(rt))
            {
                return Err(
                    "dynamic client registration did not confirm a supported authorization response type"
                        .into(),
                );
            }
            Some(list)
        }
        None => None,
    };

    if let Some(auth_method) = obj
        .get("token_endpoint_auth_method")
        .and_then(Value::as_str)
        && auth_method != "none"
        && client_secret.is_none()
    {
        return Err(
            "dynamic client registration required client authentication without returning a secret"
                .into(),
        );
    }

    let grants_implicit = grant_types
        .as_ref()
        .is_some_and(|list| list.contains(&"implicit"));
    let grants_hybrid = response_types.as_ref().is_some_and(|list| {
        list.iter()
            .any(|rt| _discover::is_code_id_token_response_type(rt))
    });

    Ok(ParsedDcrRegistration {
        client_id,
        client_secret,
        signed_return: grants_implicit && grants_hybrid,
    })
}

fn dynamic_client_name(company: &ProjectSlug) -> String {
    format!("instrukt {company}")
}

fn dynamic_registration_failed(server: &ProjectSlug, detail: impl std::fmt::Display) -> McpError {
    McpError::Server {
        server: server.to_string(),
        cause: format!(
            "dynamic client registration failed ({detail}); declare `sign_in.client_ref` or `sign_in.client`"
        ),
    }
}

/// Canonical RFC 7591 `"scope"` parameter for configured `sign_in.scopes`,
/// or `None` when empty.
pub(super) fn canonical_dcr_scopes(scopes: &[String]) -> Option<String> {
    (!scopes.is_empty()).then(|| scopes.join(" "))
}

/// Active dynamic registration `(return_id, scopes)` for `(company, server)`,
/// read without network contact so cached-login reuse can detect scope changes.
pub(super) fn query_active_dynamic_registration_scopes(
    conn: &Connection,
    path: &Path,
    company: &str,
    server: &str,
) -> Result<Option<(String, Option<String>)>, StateDbError> {
    conn.query_row(
        "SELECT return_id, scopes
         FROM mcp_registrations
         WHERE company = ?1 AND server = ?2 AND host_client IS NULL AND declared = 0 AND retired_at IS NULL
         LIMIT 1",
        params![company, server],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .map_err(StateDbError::sqlite(path))
}

fn build_signed_return_dcr_body(
    company: &ProjectSlug,
    return_address: &str,
    scopes: &[String],
) -> Value {
    let mut request_body = json!({
        "client_name": dynamic_client_name(company),
        "redirect_uris": [return_address],
        "grant_types": ["authorization_code", "implicit", "refresh_token"],
        "response_types": ["code", "code id_token"],
        "token_endpoint_auth_method": "none",
    });
    if let Some(scope) = canonical_dcr_scopes(scopes) {
        request_body["scope"] = json!(scope);
    }
    request_body
}

fn register_dynamic_signed_return(
    server: &ProjectSlug,
    company: &ProjectSlug,
    endpoint: &str,
    return_address: &str,
    scopes: &[String],
    counting: _http::CallCounting<'_>,
) -> Result<ParsedDcrRegistration, McpError> {
    let http_client = _http::client(
        server.as_str(),
        Duration::from_secs(10),
        Duration::from_secs(20),
        false,
    )?;
    let request_body = build_signed_return_dcr_body(company, return_address, scopes);
    let (status, body) = _http::run_async(server.as_str(), async {
        _http::post_json_text(&http_client, endpoint, &request_body, counting).await
    })?
    .map_err(|cause| dynamic_registration_failed(server, cause))?;
    parse_dcr_response(status, &body, return_address)
        .map_err(|cause| dynamic_registration_failed(server, cause))
}

/// Parameters for [`ensure_dynamic_registration`].
pub(super) struct DynamicRegistrationRequest<'a> {
    pub(super) home: &'a Home,
    pub(super) company: &'a ProjectSlug,
    pub(super) server: &'a ProjectSlug,
    pub(super) auth: &'a DiscoveredAuth,
    pub(super) ingress_url: &'a str,
    pub(super) scopes: &'a [String],
    pub(super) ask_signed_return: bool,
    pub(super) has_cached_login: bool,
    pub(super) login_key: super::_oauth::LoginKey<'a>,
    pub(super) generation: i64,
    pub(super) now: Timestamp,
}

/// The generation after this caller's own retirement transaction.
pub(super) struct Retirement {
    pub return_id: String,
    pub generation: i64,
}

/// Return the active dynamic registration and the retirement made by this write, if any.
///
/// When an active confidential registration's `client_secret` cannot be read
/// under `INSTRUKT_STATE_KEY`: fails closed when `has_cached_login` is true;
/// when `has_cached_login` is false (fresh interactive sign-in, e.g. after
/// `instrukt mcp sign-out`), validates or provisions `INSTRUKT_STATE_KEY` via
/// [`StateCredentialKey::ensure`] before any external DCR request (still
/// failing closed on malformed keys or unsafe `secrets.env` permissions), logs
/// a warning without secret material, and registers a fresh dynamic client that
/// retires the unreadable registration in the same write transaction.
///
/// When `ask_signed_return` is false, delegates unchanged to
/// `rmcp::transport::auth::AuthorizationManager::register_client`. When true,
/// posts the RFC 7591 JSON registration asking for `code id_token` alongside
/// `implicit` directly so the server's grant is verified and persisted.
pub(super) fn ensure_dynamic_registration(
    req: DynamicRegistrationRequest<'_>,
) -> Result<(Registration, Option<Retirement>), McpError> {
    let DynamicRegistrationRequest {
        home,
        company,
        server,
        auth,
        ingress_url,
        scopes,
        ask_signed_return,
        has_cached_login,
        login_key,
        generation,
        now,
    } = req;
    let desired_scopes = canonical_dcr_scopes(scopes);
    let existing = if let Some(read) = StateRead::open(home)? {
        read.conn()
            .query_row(
                "SELECT return_id, issuer, client_id, client_secret, return_address, signed_return, scopes
                 FROM mcp_registrations
                 WHERE company = ?1 AND server = ?2 AND host_client IS NULL AND declared = 0 AND retired_at IS NULL
                 LIMIT 1",
                params![company.as_str(), server.as_str()],
                |r| {
                    let sr: Option<i64> = r.get(5)?;
                    Ok(Registration {
                        return_id: r.get(0)?,
                        issuer: r.get(1)?,
                        client_id: r.get(2)?,
                        client_secret: r.get(3)?,
                        return_address: r.get(4)?,
                        signed_return: sr.map(|v| v != 0),
                        scopes: r.get(6)?,
                    })
                },
            )
            .optional()
            .map_err(StateDbError::sqlite(read.path()))?
    } else {
        None
    };

    let observed = existing.as_ref().map(|reg| reg.return_id.clone());
    if let Some(mut reg) = existing {
        let expected_addr = return_address_for(Some(ingress_url), &reg.return_id);
        let signed_return_ready = !ask_signed_return || reg.signed_return.is_some();
        if reg.issuer == auth.issuer
            && reg.return_address == expected_addr
            && signed_return_ready
            && reg.scopes == desired_scopes
        {
            if let Some(raw_secret) = reg.client_secret {
                let decrypted = StateCredentialKey::load(home).and_then(|key| {
                    key.decrypt(
                        CredentialAad::McpRegistrationClientSecret {
                            return_id: &reg.return_id,
                        },
                        &raw_secret,
                    )
                });
                match decrypted {
                    Ok(secret) => {
                        reg.client_secret = Some(secret);
                        return Ok((reg, None));
                    }
                    Err(err) if has_cached_login => return Err(err.into()),
                    Err(err) => {
                        // Validate or provision INSTRUKT_STATE_KEY before contacting the
                        // authorization server so malformed keys or unsafe secrets.env
                        // permissions fail closed without making an external DCR request.
                        let _ = StateCredentialKey::ensure(home)?;
                        tracing::warn!(
                            event = "mcp_dynamic_registration_secret_unreadable",
                            company = %company,
                            server = %server,
                            return_id = %reg.return_id,
                            reason = %err,
                            "retiring unreadable dynamic client registration before fresh sign-in"
                        );
                    }
                }
            } else {
                return Ok((reg, None));
            }
        }
    }

    let endpoint = auth.registration_endpoint().ok_or_else(|| McpError::Server {
        server: server.to_string(),
        cause: "authorization server offers no dynamic registration; declare `sign_in.client_ref` or `sign_in.client`".into(),
    })?;
    if !instrukt_core::config::mcp_address_admitted(endpoint) {
        return Err(McpError::Server {
            server: server.to_string(),
            cause: "registration endpoint must be https (or loopback http)".into(),
        });
    }

    let return_id = random_hex_128()?;
    let return_address = return_address_for(Some(ingress_url), &return_id);
    let (client_id, client_secret, signed_return) = if ask_signed_return {
        let parsed = register_dynamic_signed_return(
            server,
            company,
            endpoint,
            &return_address,
            scopes,
            auth.counting(),
        )?;
        (
            parsed.client_id,
            parsed.client_secret,
            Some(parsed.signed_return),
        )
    } else {
        let mut manager = _discover::auth_manager(&auth.report.url, auth)?;
        let client_name = dynamic_client_name(company);
        let scope_refs: Vec<&str> = scopes.iter().map(String::as_str).collect();
        let registered = _http::run_async(server.as_str(), async {
            manager
                .register_client(&client_name, &return_address, &scope_refs)
                .await
        })?
        .map_err(|error| dynamic_registration_failed(server, _http::sanitize_auth_error(&error)))?;
        (registered.client_id, registered.client_secret, None)
    };
    let signed_return_col = signed_return.map(i64::from);
    // Encrypt confidential dynamic client secret outside state/writer.lock.
    let encrypted_secret = match client_secret.as_deref() {
        Some(secret) => {
            let key = StateCredentialKey::ensure(home)?;
            Some(key.encrypt(
                CredentialAad::McpRegistrationClientSecret {
                    return_id: &return_id,
                },
                secret,
            )?)
        }
        None => None,
    };

    let mut db = StateDb::open(home)?;
    let path = db.path().to_path_buf();
    db.write::<_, StateDbError>(|tx| {
        let current = tx
            .query_row(
                "SELECT return_id FROM mcp_registrations
                 WHERE company = ?1 AND server = ?2 AND host_client IS NULL AND declared = 0 AND retired_at IS NULL
                 LIMIT 1",
                params![company.as_str(), server.as_str()],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(StateDbError::sqlite(&path))?;
        if current != observed {
            return Err(StateDbError::invalid(&path, "dynamic registration changed during sign-in"));
        }
        // Carry only the generation produced by this write. A prior sign-out
        // or a competing replacement must stop this discovery attempt.
        if login_key.current_generation(tx, &path)? != generation {
            return Err(StateDbError::invalid(&path, "login changed during registration"));
        }
        let retired = if let Some(old_id) = current {
            retire_registration(tx, &path, &old_id, now)?;
            Some(Retirement {
                return_id: old_id,
                generation: login_key.current_generation(tx, &path)?,
            })
        } else {
            None
        };
        tx.execute(
            "INSERT INTO mcp_registrations
             (return_id, company, server, host_client, issuer, declared, client_id, client_secret, secret_digest, return_address, registered_at, retired_at, signed_return, scopes)
             VALUES (?1, ?2, ?3, NULL, ?4, 0, ?5, ?6, NULL, ?7, ?8, NULL, ?9, ?10)",
            params![
                return_id,
                company.as_str(),
                server.as_str(),
                auth.issuer,
                client_id,
                encrypted_secret,
                return_address,
                now.to_string(),
                signed_return_col,
                desired_scopes,
            ],
        )
        .map_err(StateDbError::sqlite(&path))?;
        Ok((Registration {
            return_id,
            issuer: auth.issuer.clone(),
            client_id,
            client_secret,
            return_address,
            signed_return,
            scopes: desired_scopes,
        }, retired))
    })
    .map_err(McpError::State)
}

/// A shared host registration outlives every referencing login and retained sign-in,
/// including those belonging to a company.
pub(super) fn prune_retired_host_clients(
    conn: &Connection,
    path: &Path,
) -> Result<(), StateDbError> {
    conn.execute(
        "DELETE FROM mcp_registrations
         WHERE host_client IS NOT NULL AND retired_at IS NOT NULL
           AND NOT EXISTS (SELECT 1 FROM mcp_logins WHERE return_id = mcp_registrations.return_id)
           AND NOT EXISTS (SELECT 1 FROM mcp_sign_ins WHERE return_id = mcp_registrations.return_id)",
        [],
    ).map_err(StateDbError::sqlite(path))?;
    Ok(())
}

fn retire_registration(
    tx: &Transaction<'_>,
    path: &Path,
    return_id: &str,
    now: Timestamp,
) -> Result<(), StateDbError> {
    let now_str = now.to_string();
    tx.execute(
        "UPDATE mcp_registrations SET retired_at = ?1 WHERE return_id = ?2",
        params![now_str, return_id],
    )
    .map_err(StateDbError::sqlite(path))?;
    super::_oauth::clear_registration(tx, path, return_id, now)
}

/// Read-only non-secret registration info attached to `instrukt mcp list` output
/// when a server uses `sign_in.client_ref` or `sign_in.client`.
pub fn server_registration_hint(
    home: &Home,
    visible: &super::Visible,
) -> Result<Option<ServerRegistrationHint>, McpError> {
    let server = &visible.server;
    let Some(sign_in) = server.sign_in.as_ref() else {
        return Ok(None);
    };
    let inspection = home.clone();
    let global = Configuration::load_global(&inspection)?;
    let ingress_url = global.ingress_url()?;
    let Some(db) = StateRead::open(&inspection)? else {
        let message = if let Some(client_ref) = &sign_in.client_ref {
            format!("host client `{client_ref}` not initialized yet; run `instrukt mcp clients`")
        } else if sign_in.client.is_some() {
            "declared client registration not initialized yet".into()
        } else {
            return Ok(None);
        };
        return Ok(Some(ServerRegistrationHint::Uninitialized { message }));
    };

    if let Some(client_ref) = &sign_in.client_ref {
        let slug = ProjectSlug::parse(client_ref).map_err(|error| McpError::Server {
            server: server.name.to_string(),
            cause: error.to_string(),
        })?;
        return match query_host_row(db.conn(), db.path(), slug.as_str())? {
            Some(row) => Ok(Some(ServerRegistrationHint::Initialized {
                client_id: row.client_id,
                return_address: ingress_url
                    .as_deref()
                    .map(|base| return_address_for(Some(base), &row.return_id)),
            })),
            None => Ok(Some(ServerRegistrationHint::Uninitialized {
                message: format!(
                    "host client `{client_ref}` not initialized yet; run `instrukt mcp clients`"
                ),
            })),
        };
    }
    if let super::Origin::Company(company) = &visible.origin
        && sign_in.client.is_some()
    {
        return match query_company_row(
            db.conn(),
            db.path(),
            company.as_str(),
            server.name.as_str(),
        )? {
            Some(row) => Ok(Some(ServerRegistrationHint::Initialized {
                client_id: row.client_id,
                return_address: ingress_url
                    .as_deref()
                    .map(|base| return_address_for(Some(base), &row.return_id)),
            })),
            None => Ok(Some(ServerRegistrationHint::Uninitialized {
                message: format!(
                    "declared client registration not initialized yet; run `instrukt mcp clients --company {company}`"
                ),
            })),
        };
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use instrukt_core::ids::ProjectSlug;
    use serde_json::json;

    use super::{
        ParsedDcrRegistration, build_signed_return_dcr_body, canonical_dcr_scopes,
        parse_dcr_response,
    };

    const RETURN_ADDR: &str =
        "https://ingress.example/hooks/inbound/sign-in/0123456789abcdef0123456789abcdef";

    #[test]
    fn build_signed_return_dcr_body_includes_space_joined_scopes_when_non_empty() {
        let company = ProjectSlug::parse("acme").unwrap();
        let scopes = vec!["all".to_owned(), "openid".to_owned()];
        assert_eq!(canonical_dcr_scopes(&scopes).as_deref(), Some("all openid"));
        let body = build_signed_return_dcr_body(&company, RETURN_ADDR, &scopes);
        assert_eq!(body["scope"], json!("all openid"));
        assert_eq!(body["client_name"], json!("instrukt acme"));
        assert_eq!(body["redirect_uris"], json!([RETURN_ADDR]));
    }

    #[test]
    fn build_signed_return_dcr_body_omits_scope_when_empty() {
        let company = ProjectSlug::parse("acme").unwrap();
        assert_eq!(canonical_dcr_scopes(&[]), None);
        let body = build_signed_return_dcr_body(&company, RETURN_ADDR, &[]);
        assert!(body.get("scope").is_none());
    }

    #[test]
    fn parse_dcr_response_accepts_201_granting_code_id_token_and_implicit() {
        let body = json!({
            "client_id": "dyn-1",
            "redirect_uris": [RETURN_ADDR],
            "grant_types": ["authorization_code", "implicit", "refresh_token"],
            "response_types": ["code", "id_token code"],
            "token_endpoint_auth_method": "none",
        })
        .to_string();
        assert_eq!(
            parse_dcr_response(201, &body, RETURN_ADDR).unwrap(),
            ParsedDcrRegistration {
                client_id: "dyn-1".into(),
                client_secret: None,
                signed_return: true,
            }
        );
    }

    #[test]
    fn parse_dcr_response_records_signed_return_false_for_code_only_registration() {
        let code_only = json!({
            "client_id": "dyn-2",
            "redirect_uris": [RETURN_ADDR],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
        })
        .to_string();
        assert!(
            !parse_dcr_response(200, &code_only, RETURN_ADDR)
                .unwrap()
                .signed_return
        );
    }

    #[test]
    fn parse_dcr_response_records_signed_return_false_when_implicit_grant_omitted() {
        let hybrid_without_implicit = json!({
            "client_id": "dyn-3",
            "redirect_uris": [RETURN_ADDR],
            "grant_types": ["authorization_code"],
            "response_types": ["code", "code id_token"],
        })
        .to_string();
        assert!(
            !parse_dcr_response(201, &hybrid_without_implicit, RETURN_ADDR)
                .unwrap()
                .signed_return
        );
    }

    #[test]
    fn parse_dcr_response_rejects_unmatched_redirect_uris() {
        let wrong_redirect = json!({
            "client_id": "dyn-4",
            "redirect_uris": ["https://other.example/cb"],
        })
        .to_string();
        assert!(parse_dcr_response(201, &wrong_redirect, RETURN_ADDR).is_err());
    }

    #[test]
    fn parse_dcr_response_rejects_missing_authorization_code_grant() {
        let missing_auth_code = json!({
            "client_id": "dyn-5",
            "grant_types": ["implicit"],
        })
        .to_string();
        assert!(parse_dcr_response(201, &missing_auth_code, RETURN_ADDR).is_err());
    }

    #[test]
    fn parse_dcr_response_rejects_client_auth_method_without_secret() {
        let secret_required_but_missing = json!({
            "client_id": "dyn-6",
            "token_endpoint_auth_method": "client_secret_basic",
        })
        .to_string();
        assert!(parse_dcr_response(201, &secret_required_but_missing, RETURN_ADDR).is_err());
    }

    #[test]
    fn parse_dcr_response_rejects_error_status_without_echoing_provider_body() {
        let err = parse_dcr_response(
            400,
            r#"{"error":"invalid_client_metadata","error_description":"SECRET_LEAK_XYZ"}"#,
            RETURN_ADDR,
        )
        .unwrap_err();
        insta::assert_snapshot!(err, @"dynamic client registration endpoint returned HTTP 400");
    }
}
