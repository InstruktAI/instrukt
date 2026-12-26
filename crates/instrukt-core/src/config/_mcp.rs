//! MCP server declarations and reusable host-level OAuth clients
//! (`mcp_clients`) (`mcp-access`, "Declaration").

use std::collections::BTreeMap;

use serde_json::json;
use serde_yaml_ng::Value;

use super::_error::{ConfigError, FindingKind};
use super::_interpolate::{join, key_text};
use super::_schema::{
    KeyFinding, LayerKind, NON_BLANK_PATTERN, SECRET_REF_PATTERN, company_secret_field, schema_for,
};
use super::_url::{HTTPS_IDENTITY, HTTPS_OR_LOOPBACK, HTTPS_OR_LOOPBACK_CLEAN, is_admitted};
use crate::ids::ProjectSlug;

/// How a company home obtains a speaker's login for an MCP server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum SpeakerLogin {
    #[default]
    Stored,
    SignIn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum SignInMode {
    AuthorizationCode,
}

/// Company-local pre-registered OAuth client. Mutually exclusive with `client_ref`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SignInClient {
    /// The identifier of a client registered with the authorization server beforehand; required when `client` is declared
    #[schemars(transform = company_secret_field)]
    pub id: String,
    /// That client's secret, only for a client that has one
    #[serde(default)]
    #[schemars(transform = company_secret_field)]
    pub secret: Option<String>,
    /// Whether this client's registration at the authorization server permits the signed return (`code id_token`).
    #[serde(default)]
    #[schemars(extend("default" = false))]
    pub signed_return: bool,
}

/// Identity lookup request for non-OpenID Provider authorization servers.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SignInIdentity {
    /// Absolute https URL without credentials or fragment.
    pub url: String,
    /// Dot-separated JSON field path to the email address.
    pub email_field: String,
}

/// Sign-in settings under `mcp.<name>.sign_in`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpSignIn {
    pub scopes: Vec<String>,
    /// Key name of a reusable host-level OAuth client declared under global
    /// `mcp_clients.<name>`. Mutually exclusive with `client`.
    pub client_ref: Option<String>,
    /// Company-local pre-registered OAuth client. Mutually exclusive with
    /// `client_ref`.
    pub client: Option<SignInClient>,
    pub accept_return_without_issuer: bool,
    pub identity: Option<SignInIdentity>,
    /// Company home only: the lower-case address of the account that signs in
    /// for the company itself.
    pub company_account: Option<String>,
}

/// One declared MCP server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServer {
    /// The server's name.
    pub name: ProjectSlug,
    /// The server's network address.
    pub url: String,
    /// One line saying what the server is for.
    pub description: String,
    /// Company home only: how a speaker's login is obtained (`stored` or `sign-in`).
    pub speaker_login: SpeakerLogin,
    /// Company home only, with `speaker_login: stored`: the name under
    /// `members.<member>.credentials` whose value a speaker's call carries.
    pub credential: Option<String>,
    /// A `${NAME}` reference: the company's own login in a company home, the
    /// machine's own login in the global layer.
    pub login: Option<String>,
    /// The sign-in options of the operator, of the company's speakers or of
    /// the company itself.
    pub sign_in: Option<McpSignIn>,
    /// Company home only: explicit opt-in allowing jailed stranger-facing
    /// procedures to invoke tools on this server through the guest command proxy.
    pub allow_in_jail: bool,
}

impl McpServer {
    /// Whether its calls carry no login.
    pub fn is_open(&self) -> bool {
        self.speaker_login == SpeakerLogin::Stored
            && self.credential.is_none()
            && self.login.is_none()
            && self.sign_in.is_none()
    }

    /// The account that signs in for the company itself, where one is declared.
    pub fn company_account(&self) -> Option<&str> {
        self.sign_in.as_ref()?.company_account.as_deref()
    }
}

/// One reusable host-level OAuth client declared under global `mcp_clients.<name>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpClient {
    pub name: ProjectSlug,
    /// Required authorization server issuer URL (`https`, or loopback `http`) this client is pinned to.
    pub issuer: String,
    /// Required `${NAME}` reference into `~/.instrukt/secrets.env`.
    pub id: String,
    /// Optional `${NAME}` reference into `~/.instrukt/secrets.env`.
    pub secret: Option<String>,
    /// Optional one-line description.
    pub description: Option<String>,
    /// Whether the operator states this client's registration at the
    /// authorization server permits the OIDC `code id_token` signed return.
    pub signed_return: bool,
}

/// Whether a login may be sent to `url`: an `https` address, or an `http`
/// address on this computer's loopback, so a login never crosses the network
/// unprotected.
pub fn admitted_address(url: &str) -> bool {
    is_admitted(url, HTTPS_OR_LOOPBACK)
}

/// Whether `url` is a valid `sign_in.identity.url`: an absolute `https`
/// address without credentials or fragment.
pub fn admitted_identity_url(url: &str) -> bool {
    is_admitted(url, HTTPS_IDENTITY)
}

/// Whether `url` is a valid OAuth issuer identifier: an absolute `https` address
/// (or loopback `http` address) with no credentials, query, or fragment.
pub fn admitted_issuer_url(url: &str) -> bool {
    is_admitted(url, HTTPS_OR_LOOPBACK_CLEAN)
}

fn finding(path: &str, kind: FindingKind, message: impl Into<String>) -> KeyFinding {
    KeyFinding::new(path, kind, message)
}

/// The findings of a global `mcp_clients` map.
pub(super) fn check_clients(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(clients) = value.as_mapping() else {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            "expected a mapping of OAuth client names to declarations",
        ));
        return;
    };
    for (name, declaration) in clients {
        let name = key_text(name);
        let at = join(path, &name);
        if ProjectSlug::parse(&name).is_err() {
            out.push(finding(
                &at,
                FindingKind::InvalidValue,
                format!("mcp client `{name}`: a client name follows the grammar of a project slug"),
            ));
        }
        let Some(fields) = declaration.as_mapping() else {
            out.push(finding(
                &at,
                FindingKind::InvalidValue,
                format!("mcp client `{name}`: expected a mapping"),
            ));
            continue;
        };
        if !fields.contains_key("issuer") {
            out.push(finding(
                &join(&at, "issuer"),
                FindingKind::Missing,
                format!(
                    "mcp client `{name}`: missing `issuer` (required authorization server issuer URL this host client is pinned to)"
                ),
            ));
        }
        if !fields.contains_key("id") {
            out.push(finding(
                &join(&at, "id"),
                FindingKind::Missing,
                format!(
                    "mcp client `{name}`: missing `id` (expected a ${{NAME}} reference into ~/.instrukt/secrets.env)"
                ),
            ));
        }
        for (field, value) in fields {
            let field = key_text(field);
            let field_at = join(&at, &field);
            match field.as_str() {
                "issuer" => match value.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    Some(url) if admitted_issuer_url(url) => {}
                    _ => out.push(finding(
                        &field_at,
                        FindingKind::InvalidValue,
                        format!(
                            "mcp client `{name}`: `issuer` expects an absolute https URL (or loopback http URL) with no credentials, query, or fragment"
                        ),
                    )),
                },
                "id" | "secret" => {
                    if !value.as_str().is_some_and(super::is_secret_reference) {
                        out.push(finding(
                            &field_at,
                            FindingKind::InvalidValue,
                            format!(
                                "mcp client `{name}`: `{field}` expects an exact ${{NAME}} reference into ~/.instrukt/secrets.env; literal values are not stored"
                            ),
                        ));
                    }
                }
                "description" => match value.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    Some(text) if text.contains(['\n', '\r']) => out.push(finding(
                        &field_at,
                        FindingKind::InvalidValue,
                        format!("mcp client `{name}`: `description` is one line"),
                    )),
                    Some(_) => {}
                    None => out.push(finding(
                        &field_at,
                        FindingKind::InvalidValue,
                        format!("mcp client `{name}`: `description` expects nonempty text"),
                    )),
                },
                "signed_return" => {
                    if !value.is_bool() {
                        out.push(finding(
                            &field_at,
                            FindingKind::InvalidValue,
                            format!("mcp client `{name}`: `signed_return` expects true or false"),
                        ));
                    }
                }
                _ => out.push(finding(
                    &field_at,
                    FindingKind::UnknownKey,
                    format!(
                        "mcp client `{name}`: unknown field; a host OAuth client takes issuer, id, secret, description and signed_return"
                    ),
                )),
            }
        }
    }
}

/// The findings of an `mcp` map declared in `layer`.
pub(super) fn check(value: &Value, path: &str, layer: LayerKind, out: &mut Vec<KeyFinding>) {
    let Some(servers) = value.as_mapping() else {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            "expected a mapping of server names to declarations",
        ));
        return;
    };
    for (name, declaration) in servers {
        let name = key_text(name);
        let at = join(path, &name);
        if ProjectSlug::parse(&name).is_err() {
            out.push(finding(
                &at,
                FindingKind::InvalidValue,
                format!("server `{name}`: a server name follows the grammar of a project slug"),
            ));
        }
        let Some(fields) = declaration.as_mapping() else {
            out.push(finding(
                &at,
                FindingKind::InvalidValue,
                format!("server `{name}`: expected a mapping"),
            ));
            continue;
        };
        for required in ["url", "description"] {
            if !fields.contains_key(required) {
                out.push(finding(
                    &join(&at, required),
                    FindingKind::Missing,
                    format!("server `{name}`: missing `{required}`"),
                ));
            }
        }
        let has_credential = fields.contains_key("credential");
        let has_login = fields.contains_key("login");
        let raw_speaker_login = fields.get("speaker_login").and_then(Value::as_str);
        let is_sign_in = raw_speaker_login == Some("sign-in");
        let is_explicit_stored = raw_speaker_login == Some("stored");
        let has_company_account = fields
            .get("sign_in")
            .and_then(Value::as_mapping)
            .is_some_and(|sign_in| sign_in.contains_key("company_account"));

        if layer == LayerKind::Company && is_explicit_stored && !has_credential {
            out.push(finding(
                &join(&at, "credential"),
                FindingKind::Missing,
                format!("server `{name}`: `speaker_login: stored` requires `credential`"),
            ));
        }
        if layer == LayerKind::Company && is_sign_in && has_credential {
            out.push(finding(
                &join(&at, "credential"),
                FindingKind::InvalidValue,
                format!(
                    "server `{name}`: `credential` cannot be combined with `speaker_login: sign-in`"
                ),
            ));
        }

        for (field, value) in fields {
            let field = key_text(field);
            let field_at = join(&at, &field);
            let text = value
                .as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty());
            match field.as_str() {
                "url" if text.is_some_and(|url| !admitted_address(url)) => out.push(finding(
                    &field_at,
                    FindingKind::InvalidValue,
                    format!(
                        "server `{name}`: `url` is an https address, or an http address on this computer's loopback; a login would cross the network unprotected"
                    ),
                )),
                "description" if text.is_some_and(|text| text.contains(['\n', '\r'])) => {
                    out.push(finding(
                        &field_at,
                        FindingKind::InvalidValue,
                        format!("server `{name}`: `description` is one line"),
                    ));
                }
                "url" | "description" if text.is_some() => {}
                "url" | "description" => out.push(finding(
                    &field_at,
                    FindingKind::InvalidValue,
                    format!("server `{name}`: `{field}` expects nonempty text"),
                )),
                "speaker_login" if layer != LayerKind::Company => out.push(finding(
                    &field_at,
                    FindingKind::NotPermittedInLayer,
                    format!(
                        "server `{name}`: `speaker_login` is declared in a company home only"
                    ),
                )),
                "speaker_login" => {
                    if !matches!(value.as_str(), Some("stored" | "sign-in")) {
                        out.push(finding(
                            &field_at,
                            FindingKind::InvalidValue,
                            format!(
                                "server `{name}`: `speaker_login` expects `stored` or `sign-in`"
                            ),
                        ));
                    }
                }
                "credential" if layer != LayerKind::Company => out.push(finding(
                    &field_at,
                    FindingKind::NotPermittedInLayer,
                    format!(
                        "server `{name}`: `credential` names a member's own login and is declared in a company home only"
                    ),
                )),
                "credential" if text.is_some() => {}
                "credential" => out.push(finding(
                    &field_at,
                    FindingKind::InvalidValue,
                    format!(
                        "server `{name}`: `credential` expects the name under members.<member>.credentials"
                    ),
                )),
                "sign_in" if layer == LayerKind::Project => out.push(finding(
                    &field_at,
                    FindingKind::NotPermittedInLayer,
                    format!("server `{name}`: `sign_in` requires the global layer or a company home"),
                )),
                "sign_in" => {
                    if layer == LayerKind::Company && !is_sign_in && !has_company_account {
                        out.push(finding(
                            &field_at,
                            FindingKind::InvalidValue,
                            format!(
                                "server `{name}`: `sign_in` requires `speaker_login: sign-in` or `sign_in.company_account`"
                            ),
                        ));
                    } else {
                        if layer == LayerKind::Company && has_company_account && has_login {
                            out.push(finding(
                                &join(&field_at, "company_account"),
                                FindingKind::InvalidValue,
                                format!(
                                    "server `{name}`: the company's own login is either `login` or `sign_in.company_account`"
                                ),
                            ));
                        }
                        if layer == LayerKind::Global && fields.contains_key("login") {
                            out.push(finding(&field_at, FindingKind::InvalidValue, format!("server `{name}`: choose either `login` or `sign_in`")));
                        }
                        check_sign_in(&name, value, &field_at, layer, out);
                    }
                }
                "allow_in_jail" if layer != LayerKind::Company => out.push(finding(
                    &field_at,
                    FindingKind::NotPermittedInLayer,
                    format!(
                        "server `{name}`: `allow_in_jail` is declared in a company home only"
                    ),
                )),
                "allow_in_jail" => match value.as_bool() {
                    Some(true)
                        if !has_login && (is_sign_in || has_credential || has_company_account) =>
                    {
                        out.push(finding(
                            &field_at,
                            FindingKind::InvalidValue,
                            format!(
                                "server `{name}`: `allow_in_jail: true` requires a company `login` or an open server; jailed turns cannot use `credential`, `speaker_login: sign-in` or `sign_in.company_account` without `login`"
                            ),
                        ));
                    }
                    Some(_) => {}
                    None => out.push(finding(
                        &field_at,
                        FindingKind::InvalidValue,
                        format!("server `{name}`: `allow_in_jail` expects true or false"),
                    )),
                },
                "login" => {
                    if !value.as_str().is_some_and(super::is_secret_reference) {
                        out.push(finding(
                            &field_at,
                            FindingKind::InvalidValue,
                            format!(
                                "server `{name}`: `login` expects an exact ${{NAME}} reference into the secrets file; a literal login is not stored"
                            ),
                        ));
                    }
                }
                _ => out.push(finding(
                    &field_at,
                    FindingKind::UnknownKey,
                    format!(
                        "server `{name}`: unknown field; a server takes url, description, allow_in_jail, speaker_login, credential, sign_in and login"
                    ),
                )),
            }
        }
    }
}

fn check_sign_in(
    server: &str,
    value: &Value,
    path: &str,
    layer: LayerKind,
    out: &mut Vec<KeyFinding>,
) {
    let Some(fields) = value.as_mapping() else {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            format!("server `{server}`: `sign_in` expects a mapping"),
        ));
        return;
    };
    if layer == LayerKind::Global {
        if !fields.contains_key("client_ref") {
            out.push(finding(
                &join(path, "client_ref"),
                FindingKind::Missing,
                format!("server `{server}`: machine sign-in requires `sign_in.client_ref`"),
            ));
        }
    } else if fields.contains_key("client") && fields.contains_key("client_ref") {
        out.push(finding(
            &join(path, "client_ref"),
            FindingKind::InvalidValue,
            format!(
                "server `{server}`: `sign_in.client_ref` and `sign_in.client` are mutually exclusive"
            ),
        ));
    }
    for (field, value) in fields {
        let field = key_text(field);
        let field_at = join(path, &field);
        match field.as_str() {
            "mode" => {
                if value.as_str() != Some("authorization-code") {
                    out.push(finding(
                        &field_at,
                        FindingKind::InvalidValue,
                        format!("server `{server}`: `sign_in.mode` expects `authorization-code`"),
                    ));
                }
            }
            "scopes" => {
                let valid = value.as_sequence().is_some_and(|seq| {
                    seq.iter()
                        .all(|item| item.as_str().is_some_and(|s| !s.trim().is_empty()))
                });
                if !valid {
                    out.push(finding(
                        &field_at,
                        FindingKind::InvalidValue,
                        format!("server `{server}`: `sign_in.scopes` expects a list of nonempty scope strings"),
                    ));
                }
            }
            "client_ref" => {
                let valid = value
                    .as_str()
                    .is_some_and(|s| ProjectSlug::parse(s.trim()).is_ok());
                if !valid {
                    out.push(finding(
                        &field_at,
                        FindingKind::InvalidValue,
                        format!(
                            "server `{server}`: `sign_in.client_ref` expects a global mcp_clients.<name> key"
                        ),
                    ));
                }
            }
            "client" | "identity" | "company_account" if layer == LayerKind::Global => out.push(finding(
                &field_at, FindingKind::NotPermittedInLayer, format!("server `{server}`: `sign_in.{field}` is only available in a company home"),
            )),
            "client" => check_sign_in_client(server, value, &field_at, out),
            "accept_return_without_issuer" => {
                if !value.is_bool() {
                    out.push(finding(
                        &field_at,
                        FindingKind::InvalidValue,
                        format!(
                            "server `{server}`: `sign_in.accept_return_without_issuer` expects true or false"
                        ),
                    ));
                }
            }
            "identity" => check_sign_in_identity(server, value, &field_at, out),
            "company_account" => {
                if !value.as_str().is_some_and(super::_helpdesk::is_valid_email_addr) {
                    out.push(finding(
                        &field_at,
                        FindingKind::InvalidValue,
                        format!(
                            "server `{server}`: `sign_in.company_account` expects the email address of the account that signs in for the company"
                        ),
                    ));
                }
            }
            _ => out.push(finding(
                &field_at,
                FindingKind::UnknownKey,
                format!(
                    "server `{server}`: unknown `sign_in` field; `sign_in` takes mode, scopes, client_ref, client, accept_return_without_issuer, identity and company_account"
                ),
            )),
        }
    }
}

fn check_sign_in_client(server: &str, value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(fields) = value.as_mapping() else {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            format!("server `{server}`: `sign_in.client` expects a mapping with `id` and optional `secret`"),
        ));
        return;
    };
    if !fields.contains_key("id") {
        out.push(finding(
            &join(path, "id"),
            FindingKind::Missing,
            format!("server `{server}`: `sign_in.client` requires `id`"),
        ));
    }
    for (field, value) in fields {
        let field = key_text(field);
        let field_at = join(path, &field);
        match field.as_str() {
            "id" | "secret" => {
                if !value.as_str().is_some_and(super::is_secret_reference) {
                    out.push(finding(
                        &field_at,
                        FindingKind::InvalidValue,
                        format!(
                            "server `{server}`: `sign_in.client.{field}` expects an exact ${{NAME}} reference into the company home's secrets.env; a literal value is not stored"
                        ),
                    ));
                }
            }
            "signed_return" => {
                if !value.is_bool() {
                    out.push(finding(
                        &field_at,
                        FindingKind::InvalidValue,
                        format!(
                            "server `{server}`: `sign_in.client.signed_return` expects true or false"
                        ),
                    ));
                }
            }
            _ => out.push(finding(
                &field_at,
                FindingKind::UnknownKey,
                format!(
                    "server `{server}`: unknown `sign_in.client` field; takes id, secret and signed_return"
                ),
            )),
        }
    }
}

fn check_sign_in_identity(server: &str, value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(fields) = value.as_mapping() else {
        out.push(finding(
            path,
            FindingKind::InvalidValue,
            format!("server `{server}`: `sign_in.identity` expects a mapping with `url` and `email_field`"),
        ));
        return;
    };
    for required in ["url", "email_field"] {
        if !fields.contains_key(required) {
            out.push(finding(
                &join(path, required),
                FindingKind::Missing,
                format!("server `{server}`: `sign_in.identity` requires `{required}`"),
            ));
        }
    }
    for (field, value) in fields {
        let field = key_text(field);
        let field_at = join(path, &field);
        match field.as_str() {
            "url" => {
                let valid = value
                    .as_str()
                    .map(str::trim)
                    .is_some_and(admitted_identity_url);
                if !valid {
                    out.push(finding(
                        &field_at,
                        FindingKind::InvalidValue,
                        format!(
                            "server `{server}`: `sign_in.identity.url` expects an absolute https address without credentials or fragment"
                        ),
                    ));
                }
            }
            "email_field" => {
                let valid = value.as_str().map(str::trim).is_some_and(|field| {
                    !field.is_empty() && field.split('.').all(|seg| !seg.is_empty())
                });
                if !valid {
                    out.push(finding(
                        &field_at,
                        FindingKind::InvalidValue,
                        format!(
                            "server `{server}`: `sign_in.identity.email_field` expects a nonempty dot-separated JSON field path"
                        ),
                    ));
                }
            }
            _ => out.push(finding(
                &field_at,
                FindingKind::UnknownKey,
                format!(
                    "server `{server}`: unknown `sign_in.identity` field; takes url and email_field"
                ),
            )),
        }
    }
}

/// Both machine and company references resolve against the global catalog.
pub(super) fn check_client_refs(
    source: &Value,
    global_doc: Option<&Value>,
    out: &mut Vec<KeyFinding>,
) {
    let Some(servers) = source.get("mcp").and_then(Value::as_mapping) else {
        return;
    };
    let global_clients = global_doc
        .and_then(|doc| doc.get("mcp_clients"))
        .and_then(Value::as_mapping);

    for (name, declaration) in servers {
        let name = key_text(name);
        let Some(sign_in) = declaration.get("sign_in").and_then(Value::as_mapping) else {
            continue;
        };
        if let Some(client_ref) = sign_in
            .get("client_ref")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let exists = global_clients
                .is_some_and(|clients| clients.contains_key(Value::String(client_ref.to_owned())));
            if !exists {
                out.push(finding(
                    &format!("mcp.{name}.sign_in.client_ref"),
                    FindingKind::UnresolvedReference,
                    format!(
                        "server `{name}`: `sign_in.client_ref` must name a client declared under global `mcp_clients`"
                    ),
                ));
            }
        }
    }
}

/// Sign-in options with `speaker_login: sign-in`, `company_account` or both.
#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct CompanySignInWire {
    /// `authorization-code` (interactive browser sign-in).
    #[serde(default, rename = "mode")]
    #[schemars(extend("default" = "authorization-code"))]
    _mode: Option<SignInMode>,
    /// OAuth scopes requested during sign-in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(schema_with = "nonempty_string_list_schema")]
    scopes: Vec<String>,
    /// Key name of a reusable host-level OAuth client declared under global `mcp_clients.<name>`. Mutually exclusive with `client`.
    #[serde(default)]
    client_ref: Option<String>,
    /// Company-local pre-registered OAuth client. Mutually exclusive with `client_ref`.
    #[serde(default)]
    client: Option<SignInClient>,
    /// Accept an OAuth return without RFC 9207 `iss` parameter.
    #[serde(default)]
    #[schemars(extend("default" = false))]
    accept_return_without_issuer: bool,
    /// Identity lookup request for non-OpenID Provider authorization servers.
    #[serde(default)]
    identity: Option<SignInIdentity>,
    /// Email address of the account that signs in for the company itself, for work nobody is asking for. Mutually exclusive with `login`.
    #[serde(default)]
    company_account: Option<String>,
}

/// Sign in as the machine operator with a host client.
#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct GlobalSignInWire {
    /// `authorization-code` (interactive browser sign-in).
    #[serde(default, rename = "mode")]
    #[schemars(extend("default" = "authorization-code"))]
    _mode: Option<SignInMode>,
    /// OAuth scopes requested during sign-in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(schema_with = "nonempty_string_list_schema")]
    scopes: Vec<String>,
    /// Client declared under global mcp_clients.
    #[schemars(regex(pattern = NON_BLANK_PATTERN))]
    client_ref: String,
    /// Accept an OAuth return without RFC 9207 `iss` parameter.
    #[serde(default)]
    #[schemars(extend("default" = false))]
    accept_return_without_issuer: bool,
}

fn nonempty_string_list_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "type": "array",
        "items": {"type": "string", "minLength": 1}
    })
}

/// One server, under a name following the grammar of a project slug.
#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct CompanyMcpServerWire {
    /// Remote Streamable HTTP MCP server URL (https, or loopback http).
    url: String,
    /// One-line description of what this MCP server is for.
    description: String,
    /// Exact ${NAME} reference into secrets.env (set with `instrukt secrets set`).
    #[serde(default)]
    #[schemars(regex(pattern = SECRET_REF_PATTERN))]
    login: Option<String>,
    /// How a speaker's login is obtained: `stored` (per-member credential) or `sign-in` (OAuth).
    #[serde(default)]
    #[schemars(extend("default" = "stored"))]
    speaker_login: SpeakerLogin,
    /// With `speaker_login: stored`, the credential key under `members.<member>.credentials`.
    #[serde(default)]
    credential: Option<String>,
    /// Sign-in options with `speaker_login: sign-in`, `company_account` or both.
    #[serde(default)]
    sign_in: Option<CompanySignInWire>,
    /// Explicit opt-in allowing jailed stranger-facing procedures to reach this server through the guest command proxy.
    #[serde(default)]
    #[schemars(extend("default" = false))]
    allow_in_jail: bool,
}

/// One server, under a name following the grammar of a project slug.
#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(extend("not" = {"required": ["login", "sign_in"]}))]
struct GlobalMcpServerWire {
    /// Remote Streamable HTTP MCP server URL (https, or loopback http).
    url: String,
    /// One-line description of what this MCP server is for.
    description: String,
    /// Exact ${NAME} reference into secrets.env (set with `instrukt secrets set`).
    #[serde(default)]
    #[schemars(regex(pattern = SECRET_REF_PATTERN))]
    login: Option<String>,
    /// Sign in as the machine operator with a host client.
    #[serde(default)]
    sign_in: Option<GlobalSignInWire>,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct McpClientWire {
    /// Required authorization server issuer URL (https, or loopback http) this host client is pinned to; sign-in refuses any other issuer before reading the secret.
    issuer: String,
    /// Required ${NAME} reference into ~/.instrukt/secrets.env (set with `instrukt secrets set`).
    #[schemars(regex(pattern = SECRET_REF_PATTERN))]
    id: String,
    #[serde(default)]
    #[schemars(regex(pattern = SECRET_REF_PATTERN))]
    secret: Option<String>,
    /// Optional one-line description of this shared host OAuth client.
    #[serde(default)]
    description: Option<String>,
    /// Whether this client's registration at the authorization server permits the signed return (`code id_token`).
    #[serde(default)]
    #[schemars(extend("default" = false))]
    signed_return: bool,
}

impl From<CompanySignInWire> for McpSignIn {
    fn from(wire: CompanySignInWire) -> Self {
        Self {
            scopes: wire
                .scopes
                .into_iter()
                .map(|s| s.trim().to_owned())
                .collect(),
            client_ref: wire.client_ref.map(|s| s.trim().to_owned()),
            client: wire.client.map(|c| SignInClient {
                id: c.id.trim().to_owned(),
                secret: c.secret.map(|s| s.trim().to_owned()),
                signed_return: c.signed_return,
            }),
            accept_return_without_issuer: wire.accept_return_without_issuer,
            identity: wire.identity.map(|id| SignInIdentity {
                url: id.url.trim().to_owned(),
                email_field: id.email_field.trim().to_owned(),
            }),
            company_account: wire
                .company_account
                .map(|account| account.trim().to_lowercase()),
        }
    }
}

impl From<GlobalSignInWire> for McpSignIn {
    fn from(wire: GlobalSignInWire) -> Self {
        Self {
            scopes: wire
                .scopes
                .into_iter()
                .map(|s| s.trim().to_owned())
                .collect(),
            client_ref: Some(wire.client_ref.trim().to_owned()),
            client: None,
            accept_return_without_issuer: wire.accept_return_without_issuer,
            identity: None,
            company_account: None,
        }
    }
}

/// The servers an `mcp` value declared in `layer` names, by name.
pub(super) fn servers(
    raw: Option<&Value>,
    layer: LayerKind,
) -> Result<BTreeMap<ProjectSlug, McpServer>, ConfigError> {
    let Some(raw) = raw else {
        return Ok(BTreeMap::new());
    };
    let mut found = Vec::new();
    check(raw, "mcp", layer, &mut found);
    if let Some(first) = found.first() {
        return Err(ConfigError::InvalidValue {
            key: first.key.clone(),
            message: first.message.clone(),
        });
    }
    let mut servers = BTreeMap::new();
    if layer == LayerKind::Global {
        let decoded: BTreeMap<String, GlobalMcpServerWire> = serde_yaml_ng::from_value(raw.clone())
            .map_err(|_| ConfigError::InvalidValue {
                key: "mcp".into(),
                message: "expected a mapping of server names to declarations".into(),
            })?;
        for (name, wire) in decoded {
            let name = ProjectSlug::parse(&name).map_err(|e| ConfigError::InvalidValue {
                key: "mcp".into(),
                message: e.to_string(),
            })?;
            servers.insert(
                name.clone(),
                McpServer {
                    name,
                    url: wire.url.trim().to_owned(),
                    description: wire.description.trim().to_owned(),
                    speaker_login: SpeakerLogin::Stored,
                    credential: None,
                    login: wire.login.map(|s| s.trim().to_owned()),
                    sign_in: wire.sign_in.map(McpSignIn::from),
                    allow_in_jail: false,
                },
            );
        }
        return Ok(servers);
    }
    let decoded: BTreeMap<String, CompanyMcpServerWire> = serde_yaml_ng::from_value(raw.clone())
        .map_err(|_| ConfigError::InvalidValue {
            key: "mcp".into(),
            message: "expected a mapping of server names to declarations".into(),
        })?;
    for (name, wire) in decoded {
        let name = ProjectSlug::parse(&name).map_err(|e| ConfigError::InvalidValue {
            key: "mcp".into(),
            message: e.to_string(),
        })?;
        let speaker_login = wire.speaker_login;
        let sign_in = wire
            .sign_in
            .map(McpSignIn::from)
            .or_else(|| (speaker_login == SpeakerLogin::SignIn).then(McpSignIn::default));
        servers.insert(
            name.clone(),
            McpServer {
                name,
                url: wire.url.trim().to_owned(),
                description: wire.description.trim().to_owned(),
                speaker_login,
                credential: wire.credential.map(|s| s.trim().to_owned()),
                login: wire.login.map(|s| s.trim().to_owned()),
                sign_in,
                allow_in_jail: wire.allow_in_jail,
            },
        );
    }
    Ok(servers)
}

/// The reusable host-level OAuth clients declared under global `mcp_clients`.
pub(super) fn clients(
    raw: Option<&Value>,
) -> Result<BTreeMap<ProjectSlug, McpClient>, ConfigError> {
    let Some(raw) = raw else {
        return Ok(BTreeMap::new());
    };
    let mut found = Vec::new();
    check_clients(raw, "mcp_clients", &mut found);
    if let Some(first) = found.first() {
        return Err(ConfigError::InvalidValue {
            key: first.key.clone(),
            message: first.message.clone(),
        });
    }
    let decoded: BTreeMap<String, McpClientWire> =
        serde_yaml_ng::from_value(raw.clone()).map_err(|_| ConfigError::InvalidValue {
            key: "mcp_clients".into(),
            message: "expected a mapping of OAuth client names to declarations".into(),
        })?;
    let mut clients = BTreeMap::new();
    for (name, wire) in decoded {
        let name = ProjectSlug::parse(&name).map_err(|e| ConfigError::InvalidValue {
            key: "mcp_clients".into(),
            message: e.to_string(),
        })?;
        clients.insert(
            name.clone(),
            McpClient {
                name,
                issuer: wire.issuer.trim().to_owned(),
                id: wire.id.trim().to_owned(),
                secret: wire.secret.map(|s| s.trim().to_owned()),
                description: wire.description.map(|s| s.trim().to_owned()),
                signed_return: wire.signed_return,
            },
        );
    }
    Ok(clients)
}

/// JSON Schema for `mcp` in `layer`.
pub(super) fn mcp_json_schema(layer: LayerKind) -> serde_json::Value {
    let mut schema = match layer {
        LayerKind::Company => schema_for::<BTreeMap<String, CompanyMcpServerWire>>(),
        LayerKind::Global | LayerKind::Project => {
            schema_for::<BTreeMap<String, GlobalMcpServerWire>>()
        }
    };
    schema["description"] = json!(match layer {
        LayerKind::Company => {
            "The MCP servers whose tools the company's agent calls, one named declaration \
             each; a declaration here replaces the machine-wide one of the same name for \
             this company."
        }
        LayerKind::Global | LayerKind::Project => {
            "The MCP servers whose tools this computer's agents call, one named declaration \
             each; a company home's declaration of the same name replaces it for that company."
        }
    });
    schema
}

/// JSON Schema for global `mcp_clients`.
pub(super) fn mcp_clients_json_schema() -> serde_json::Value {
    let mut schema = schema_for::<BTreeMap<String, McpClientWire>>();
    schema["description"] = json!(
        "Reusable host-level OAuth clients available to machine and company servers via `sign_in.client_ref`."
    );
    schema
}

#[cfg(test)]
mod tests {
    use super::*;

    fn judged(text: &str, layer: LayerKind) -> Vec<(String, FindingKind)> {
        let mut out = Vec::new();
        check(
            &serde_yaml_ng::from_str(text).unwrap(),
            "mcp",
            layer,
            &mut out,
        );
        out.into_iter().map(|f| (f.key, f.kind)).collect()
    }

    #[test]
    fn machine_sign_in_requires_a_host_client() {
        let errors = judged(
            "files: {url: 'https://files.example', description: Files, sign_in: {}}",
            LayerKind::Global,
        );
        assert!(matches!(errors.as_slice(), [(_, FindingKind::Missing)]));
    }

    #[test]
    fn machine_client_must_exist_in_the_same_document() {
        let doc = serde_yaml_ng::from_str("mcp: {files: {sign_in: {client_ref: absent}}}").unwrap();
        let mut findings = Vec::new();
        check_client_refs(&doc, Some(&doc), &mut findings);
        assert!(matches!(
            findings.as_slice(),
            [KeyFinding {
                kind: FindingKind::UnresolvedReference,
                ..
            }]
        ));
    }

    #[test]
    fn machine_login_cannot_override_consent() {
        let errors = judged(
            "files: {url: 'https://files.example', description: Files, login: '${TOKEN}', sign_in: {client_ref: files}}",
            LayerKind::Global,
        );
        assert!(matches!(
            errors.as_slice(),
            [(_, FindingKind::InvalidValue)]
        ));
    }

    #[test]
    fn machine_sign_in_rejects_company_options_even_when_null() {
        let errors = judged(
            "files: {url: 'https://files.example', description: Files, sign_in: {client_ref: files, identity: null, client: null}}",
            LayerKind::Global,
        );
        assert!(matches!(
            errors.as_slice(),
            [
                (_, FindingKind::NotPermittedInLayer),
                (_, FindingKind::NotPermittedInLayer)
            ]
        ));
    }

    #[test]
    fn a_complete_declaration_has_no_findings_in_either_place() {
        let company = "erp: {url: 'https://erp.example/mcp', description: ERP, credential: erp, login: '${ERP_LOGIN}'}\nwiki: {url: 'https://wiki.example/mcp', description: Wiki}\n";
        assert_eq!(judged(company, LayerKind::Company), []);
        let machine = "search: {url: 'https://search.example/mcp', description: Search, login: '${SEARCH_LOGIN}'}\n";
        assert_eq!(judged(machine, LayerKind::Global), []);
    }

    #[test]
    fn misdeclared_servers_are_findings_naming_the_server_and_the_field() {
        use FindingKind::{InvalidValue, Missing, NotPermittedInLayer, UnknownKey};
        assert_eq!(
            judged(
                "a: {url: 'https://a.example', description: A, login: plain, extra: 1}\nb: {description: B, login: '${B}'}\n",
                LayerKind::Company
            ),
            [
                ("mcp.a.login".to_owned(), InvalidValue),
                ("mcp.a.extra".to_owned(), UnknownKey),
                ("mcp.b.url".to_owned(), Missing),
            ]
        );
        assert_eq!(
            judged(
                "c: {url: 'https://c.example', description: C, credential: c}\n",
                LayerKind::Global
            ),
            [("mcp.c.credential".to_owned(), NotPermittedInLayer)]
        );
    }

    #[test]
    fn a_login_goes_only_to_https_or_this_computers_loopback() {
        for admitted in [
            "https://erp.example/mcp",
            "http://127.0.0.1:8080/mcp",
            "http://localhost/mcp",
            "http://[::1]:9000/mcp",
        ] {
            assert!(admitted_address(admitted));
        }
        for refused in [
            "http://erp.example/mcp",
            "http://10.0.0.5/mcp",
            "ftp://erp.example/mcp",
            "erp.example/mcp",
        ] {
            assert!(!admitted_address(refused));
        }
        assert_eq!(
            judged(
                "a: {url: 'http://erp.example/mcp', description: A}\nb: {url: 'https://b.example', description: \"two\\nlines\"}\n",
                LayerKind::Company
            ),
            [
                ("mcp.a.url".to_owned(), FindingKind::InvalidValue),
                ("mcp.b.description".to_owned(), FindingKind::InvalidValue),
            ]
        );
    }

    #[test]
    fn declared_servers_are_read_with_their_logins_as_references() {
        let servers = servers(
            Some(&serde_yaml_ng::from_str(
                "erp: {url: 'https://erp.example/mcp', description: ERP, credential: erp, login: '${ERP_LOGIN}'}\nwiki: {url: 'https://wiki.example/mcp', description: Wiki}\n",
            )
            .unwrap()),
            LayerKind::Company,
        )
        .unwrap();
        let erp = &servers[&ProjectSlug::parse("erp").unwrap()];
        assert_eq!(erp.credential.as_deref(), Some("erp"));
        assert!(
            erp.login
                .as_deref()
                .is_some_and(crate::config::is_secret_reference)
        );
        assert!(servers[&ProjectSlug::parse("wiki").unwrap()].is_open());
    }

    #[test]
    fn a_company_account_stands_with_or_without_member_sign_in() {
        let yaml = "\
unattended: {url: 'https://a.example/mcp', description: A, sign_in: {company_account: Ops@Acme.test}}
both: {url: 'https://b.example/mcp', description: B, speaker_login: sign-in, sign_in: {company_account: ops@acme.test}}
members: {url: 'https://c.example/mcp', description: C, credential: crm, sign_in: {company_account: ops@acme.test}}
";
        assert_eq!(judged(yaml, LayerKind::Company), []);
        let parsed = servers(
            Some(&serde_yaml_ng::from_str(yaml).unwrap()),
            LayerKind::Company,
        )
        .unwrap();
        let unattended = &parsed[&ProjectSlug::parse("unattended").unwrap()];
        assert_eq!(unattended.company_account(), Some("ops@acme.test"));
        assert!(!unattended.is_open());
    }

    #[test]
    fn a_company_account_is_one_address_in_a_company_home_in_place_of_a_login() {
        use FindingKind::{InvalidValue, NotPermittedInLayer};
        assert_eq!(
            judged(
                "a: {url: 'https://a.example/mcp', description: A, sign_in: {company_account: ops}}\nb: {url: 'https://b.example/mcp', description: B, login: '${B}', sign_in: {company_account: ops@acme.test}}\nc: {url: 'https://c.example/mcp', description: C, sign_in: {company_account: ops@acme.test}, allow_in_jail: true}\nd: {url: 'https://d.example/mcp', description: D, sign_in: {scopes: [read]}}\n",
                LayerKind::Company
            ),
            [
                ("mcp.a.sign_in.company_account".to_owned(), InvalidValue),
                ("mcp.b.sign_in.company_account".to_owned(), InvalidValue),
                ("mcp.c.allow_in_jail".to_owned(), InvalidValue),
                ("mcp.d.sign_in".to_owned(), InvalidValue),
            ]
        );
        assert_eq!(
            judged(
                "g: {url: 'https://g.example/mcp', description: G, sign_in: {client_ref: g, company_account: ops@acme.test}}\n",
                LayerKind::Global
            ),
            [(
                "mcp.g.sign_in.company_account".to_owned(),
                NotPermittedInLayer
            )]
        );
    }

    #[test]
    fn sign_in_client_ref_validates_cleanly() {
        let company_yaml = "drive:\n  url: 'https://drive.example/mcp'\n  description: Drive\n  speaker_login: sign-in\n  sign_in:\n    client_ref: google\n    scopes: ['drive.readonly']\n";
        assert_eq!(judged(company_yaml, LayerKind::Company), []);

        let conflict = "drive:\n  url: 'https://drive.example/mcp'\n  description: Drive\n  speaker_login: sign-in\n  sign_in:\n    client_ref: google\n    client: {id: '${ID}'}\n";
        assert_eq!(
            judged(conflict, LayerKind::Company),
            [(
                "mcp.drive.sign_in.client_ref".to_owned(),
                FindingKind::InvalidValue
            )]
        );
    }

    #[test]
    fn mcp_clients_and_cross_refs_reject_missing_global_client() {
        let mut out = Vec::new();
        let clients_val: Value = serde_yaml_ng::from_str(
            "google: {issuer: 'https://accounts.google.com', id: '${GOOGLE_ID}', secret: '${GOOGLE_SECRET}', description: Google}\n",
        )
        .unwrap();
        check_clients(&clients_val, "mcp_clients", &mut out);
        assert!(out.is_empty());

        let missing_issuer: Value =
            serde_yaml_ng::from_str("google: {id: '${GOOGLE_ID}'}\n").unwrap();
        let mut issuer_out = Vec::new();
        check_clients(&missing_issuer, "mcp_clients", &mut issuer_out);
        assert_eq!(
            issuer_out
                .into_iter()
                .map(|f| (f.key, f.kind))
                .collect::<Vec<_>>(),
            [("mcp_clients.google.issuer".to_owned(), FindingKind::Missing)]
        );

        let company_doc: Value = serde_yaml_ng::from_str(
            "mcp:\n  drive: {url: 'https://d.example/mcp', description: D, speaker_login: sign-in, sign_in: {client_ref: missing}}\n",
        )
        .unwrap();
        let global_doc: Value = serde_yaml_ng::from_str(
            "mcp_clients: {google: {issuer: 'https://accounts.google.com', id: '${GOOGLE_ID}'}}\n",
        )
        .unwrap();
        check_client_refs(&company_doc, Some(&global_doc), &mut out);
        let pairs: Vec<_> = out.into_iter().map(|f| (f.key, f.kind)).collect();
        assert_eq!(
            pairs,
            [(
                "mcp.drive.sign_in.client_ref".to_owned(),
                FindingKind::UnresolvedReference
            )]
        );
    }

    #[test]
    fn sign_in_client_signed_return_parses_explicit_true() {
        let yaml = "\
enabled:
  url: 'https://b.example/mcp'
  description: B
  speaker_login: sign-in
  sign_in:
    client: {id: '${B_ID}', signed_return: true}
";
        let parsed = servers(
            Some(&serde_yaml_ng::from_str(yaml).unwrap()),
            LayerKind::Company,
        )
        .unwrap();
        assert!(
            parsed[&ProjectSlug::parse("enabled").unwrap()]
                .sign_in
                .as_ref()
                .unwrap()
                .client
                .as_ref()
                .unwrap()
                .signed_return
        );
    }

    #[test]
    fn sign_in_client_signed_return_rejects_non_boolean_value() {
        let yaml = "\
a:
  url: 'https://a.example/mcp'
  description: A
  speaker_login: sign-in
  sign_in:
    client: {id: '${A_ID}', signed_return: 'yes'}
";
        assert_eq!(
            judged(yaml, LayerKind::Company),
            [(
                "mcp.a.sign_in.client.signed_return".to_owned(),
                FindingKind::InvalidValue
            )]
        );
    }

    #[test]
    fn mcp_clients_signed_return_parses_explicit_true() {
        let yaml = "enabled: {issuer: 'https://id.example', id: '${B_ID}', signed_return: true}\n";
        let parsed = clients(Some(&serde_yaml_ng::from_str(yaml).unwrap())).unwrap();
        assert!(parsed[&ProjectSlug::parse("enabled").unwrap()].signed_return);
    }

    #[test]
    fn mcp_clients_signed_return_rejects_non_boolean_value() {
        let invalid_yaml =
            "str_val: {issuer: 'https://id.example', id: '${A_ID}', signed_return: 'yes'}\n";
        let mut out = Vec::new();
        check_clients(
            &serde_yaml_ng::from_str(invalid_yaml).unwrap(),
            "mcp_clients",
            &mut out,
        );
        let pairs: Vec<_> = out.into_iter().map(|f| (f.key, f.kind)).collect();
        assert_eq!(
            pairs,
            [(
                "mcp_clients.str_val.signed_return".to_owned(),
                FindingKind::InvalidValue
            )]
        );
    }

    #[test]
    fn allow_in_jail_defaults_false_and_parses_explicit_booleans() {
        let yaml = "\
internal:
  url: 'https://staff.example/mcp'
  description: Staff tools
  credential: staff
  login: '${STAFF_LOGIN}'
explicit_false:
  url: 'https://staff2.example/mcp'
  description: Staff tools explicit false
  credential: staff
  login: '${STAFF2_LOGIN}'
  allow_in_jail: false
helpdesk:
  url: 'https://shop.example/wp-json/mcp/mcp-adapter-default-server'
  description: Read-only customer help-desk tools
  login: '${WP_HELPDESK_LOGIN}'
  allow_in_jail: true
public_catalog:
  url: 'https://catalog.example/mcp'
  description: Open public catalog tools
  allow_in_jail: true
";
        assert_eq!(judged(yaml, LayerKind::Company), []);
        let parsed = servers(
            Some(&serde_yaml_ng::from_str(yaml).unwrap()),
            LayerKind::Company,
        )
        .unwrap();
        assert!(!parsed[&ProjectSlug::parse("internal").unwrap()].allow_in_jail);
        assert!(!parsed[&ProjectSlug::parse("explicit_false").unwrap()].allow_in_jail);
        let helpdesk = &parsed[&ProjectSlug::parse("helpdesk").unwrap()];
        assert!(helpdesk.allow_in_jail);
        assert!(helpdesk.credential.is_none());
        assert_eq!(helpdesk.login.as_deref(), Some("${WP_HELPDESK_LOGIN}"));
        assert!(!helpdesk.is_open());
        let catalog = &parsed[&ProjectSlug::parse("public_catalog").unwrap()];
        assert!(catalog.allow_in_jail);
        assert!(catalog.is_open());
    }

    #[test]
    fn allow_in_jail_validation_enforces_layer_type_and_login_rules() {
        use FindingKind::{InvalidValue, NotPermittedInLayer};
        assert_eq!(
            judged(
                "g: {url: 'https://g.example/mcp', description: G, allow_in_jail: true}\n",
                LayerKind::Global
            ),
            [("mcp.g.allow_in_jail".to_owned(), NotPermittedInLayer)]
        );
        assert_eq!(
            judged(
                "p: {url: 'https://p.example/mcp', description: P, allow_in_jail: true}\n",
                LayerKind::Project
            ),
            [("mcp.p.allow_in_jail".to_owned(), NotPermittedInLayer)]
        );
        assert_eq!(
            judged(
                "bad_type: {url: 'https://a.example/mcp', description: A, allow_in_jail: 'yes'}\n",
                LayerKind::Company
            ),
            [("mcp.bad_type.allow_in_jail".to_owned(), InvalidValue)]
        );
        assert_eq!(
            judged(
                "signin_no_login: {url: 'https://b.example/mcp', description: B, speaker_login: sign-in, allow_in_jail: true}\ncred_no_login: {url: 'https://c.example/mcp', description: C, credential: erp, allow_in_jail: true}\nhost_service_login_only: {url: 'https://d.example/mcp', description: D, login: '${D}', allow_in_jail: false}\n",
                LayerKind::Company
            ),
            [
                ("mcp.signin_no_login.allow_in_jail".to_owned(), InvalidValue),
                ("mcp.cred_no_login.allow_in_jail".to_owned(), InvalidValue),
            ]
        );
    }
}
