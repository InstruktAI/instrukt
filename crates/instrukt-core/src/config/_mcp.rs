//! MCP server declarations and reusable host-level OAuth clients
//! (`mcp_clients`) (`mcp-access`, "Declaration").

use std::collections::BTreeMap;

use serde_json::json;
use serde_yaml_ng::Value;

use super::_error::{ConfigError, FindingKind};
use super::_interpolate::{join, key_text};
use super::_schema::{KeyFinding, LayerKind};
use crate::ids::ProjectSlug;

/// How a company home obtains a speaker's login for an MCP server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpeakerLogin {
    #[default]
    Stored,
    SignIn,
}

/// A pre-registered OAuth client declared directly in a company home under
/// `mcp.<name>.sign_in.client`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignInClient {
    /// `${NAME}` reference in the company home's `secrets.env`.
    pub id: String,
    /// Optional `${NAME}` reference in the company home's `secrets.env`.
    pub secret: Option<String>,
    /// Whether the operator states this client's registration at the
    /// authorization server permits the OIDC `code id_token` signed return.
    pub signed_return: bool,
}

/// Custom identity endpoint for a non-OpenID Provider authorization server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignInIdentity {
    /// Absolute `https` address (without credentials or fragment).
    pub url: String,
    /// Dot-separated path into the JSON response holding the email address.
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
    /// The operator's sign-in options or those of the company's speakers.
    pub sign_in: Option<McpSignIn>,
}

impl McpServer {
    /// Whether its calls carry no login.
    pub fn is_open(&self) -> bool {
        self.speaker_login == SpeakerLogin::Stored
            && self.credential.is_none()
            && self.login.is_none()
            && self.sign_in.is_none()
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
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    match parsed.scheme() {
        "https" => parsed.host().is_some(),
        "http" => match parsed.host() {
            Some(url::Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
            Some(url::Host::Ipv4(address)) => address.is_loopback(),
            Some(url::Host::Ipv6(address)) => address.is_loopback(),
            None => false,
        },
        _ => false,
    }
}

/// Whether `url` is a valid `sign_in.identity.url`: an absolute `https`
/// address (or loopback `http`? No — spec states absolute `https` without
/// credentials or fragment) without credentials or fragment.
pub fn admitted_identity_url(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    parsed.scheme() == "https"
        && parsed.host().is_some()
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.fragment().is_none()
}

/// Whether `url` is a valid OAuth issuer identifier: an absolute `https` address
/// (or loopback `http` address) with no credentials, query, or fragment.
pub fn admitted_issuer_url(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    admitted_address(parsed.as_str())
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.query().is_none()
        && parsed.fragment().is_none()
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
        let raw_speaker_login = fields.get("speaker_login").and_then(Value::as_str);
        let is_sign_in = raw_speaker_login == Some("sign-in");
        let is_explicit_stored = raw_speaker_login == Some("stored");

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
                    if layer == LayerKind::Company && !is_sign_in {
                        out.push(finding(
                            &field_at,
                            FindingKind::InvalidValue,
                            format!(
                                "server `{name}`: `sign_in` requires `speaker_login: sign-in`"
                            ),
                        ));
                    } else {
                        if layer == LayerKind::Global && fields.contains_key("login") {
                            out.push(finding(&field_at, FindingKind::InvalidValue, format!("server `{name}`: choose either `login` or `sign_in`")));
                        }
                        check_sign_in(&name, value, &field_at, layer, out);
                    }
                }
                "login" => {
                    if !value.as_str().is_some_and(super::is_secret_reference) {
                        out.push(finding(
                            &field_at,
                            FindingKind::InvalidValue,
                            format!(
                                "server `{name}`: `login` expects an exact ${{NAME}} reference into the secrets file; a literal login is not stored"
                            ),
                        ));
                    } else if layer == LayerKind::Company && !has_credential && !is_sign_in {
                        out.push(finding(
                            &field_at,
                            FindingKind::Missing,
                            format!(
                                "server `{name}`: a company's `login` requires `credential` or `speaker_login: sign-in`"
                            ),
                        ));
                    }
                }
                _ => out.push(finding(
                    &field_at,
                    FindingKind::UnknownKey,
                    format!(
                        "server `{name}`: unknown field; a server takes url, description, speaker_login, credential, sign_in and login"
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
            "client" | "identity" if layer == LayerKind::Global => out.push(finding(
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
            _ => out.push(finding(
                &field_at,
                FindingKind::UnknownKey,
                format!(
                    "server `{server}`: unknown `sign_in` field; `sign_in` takes mode, scopes, client_ref, client, accept_return_without_issuer and identity"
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
    for (name, declaration) in raw.as_mapping().into_iter().flatten() {
        let name = ProjectSlug::parse(&key_text(name)).map_err(|e| ConfigError::InvalidValue {
            key: "mcp".into(),
            message: e.to_string(),
        })?;
        let text = |field: &str| {
            declaration
                .get(field)
                .and_then(Value::as_str)
                .map(|text| text.trim().to_owned())
        };
        let speaker_login = match text("speaker_login").as_deref() {
            Some("sign-in") => SpeakerLogin::SignIn,
            _ => SpeakerLogin::Stored,
        };
        let sign_in = declaration
            .get("sign_in")
            .map(parse_sign_in)
            .or_else(|| (speaker_login == SpeakerLogin::SignIn).then(McpSignIn::default));
        servers.insert(
            name.clone(),
            McpServer {
                name,
                url: text("url").unwrap_or_default(),
                description: text("description").unwrap_or_default(),
                speaker_login,
                credential: text("credential"),
                login: text("login"),
                sign_in,
            },
        );
    }
    Ok(servers)
}

fn parse_sign_in(raw: &Value) -> McpSignIn {
    let scopes = raw
        .get("scopes")
        .and_then(Value::as_sequence)
        .map(|seq| {
            seq.iter()
                .filter_map(|v| v.as_str().map(|s| s.trim().to_owned()))
                .collect()
        })
        .unwrap_or_default();
    let client_ref = raw
        .get("client_ref")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_owned());
    let client = raw.get("client").map(|c| SignInClient {
        id: c
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned(),
        secret: c
            .get("secret")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_owned()),
        signed_return: c
            .get("signed_return")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    });
    let accept_return_without_issuer = raw
        .get("accept_return_without_issuer")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let identity = raw.get("identity").map(|id| SignInIdentity {
        url: id
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned(),
        email_field: id
            .get("email_field")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned(),
    });
    McpSignIn {
        scopes,
        client_ref,
        client,
        accept_return_without_issuer,
        identity,
    }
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
    let mut clients = BTreeMap::new();
    for (name, declaration) in raw.as_mapping().into_iter().flatten() {
        let name = ProjectSlug::parse(&key_text(name)).map_err(|e| ConfigError::InvalidValue {
            key: "mcp_clients".into(),
            message: e.to_string(),
        })?;
        let text = |field: &str| {
            declaration
                .get(field)
                .and_then(Value::as_str)
                .map(|text| text.trim().to_owned())
        };
        clients.insert(
            name.clone(),
            McpClient {
                name,
                issuer: text("issuer").unwrap_or_default(),
                id: text("id").unwrap_or_default(),
                secret: text("secret"),
                description: text("description"),
                signed_return: declaration
                    .get("signed_return")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            },
        );
    }
    Ok(clients)
}

/// JSON Schema for `mcp` in `layer`.
pub(super) fn mcp_json_schema(layer: LayerKind) -> serde_json::Value {
    use super::_schema::secret_reference;
    let mut properties = serde_json::Map::new();
    properties.insert(
        "url".into(),
        json!({
            "type": "string",
            "description": "Remote Streamable HTTP MCP server URL (https, or loopback http)."
        }),
    );
    properties.insert(
        "description".into(),
        json!({
            "type": "string",
            "description": "One-line description of what this MCP server is for."
        }),
    );
    properties.insert(
        "login".into(),
        json!({
            "type": "string",
            "pattern": "^\\$\\{[A-Za-z_][A-Za-z0-9_]*\\}$",
            "description": "Exact ${NAME} reference into secrets.env (set with `instrukt secrets set`)."
        }),
    );
    if layer == LayerKind::Company {
        properties.insert(
            "speaker_login".into(),
            json!({
                "enum": ["stored", "sign-in"],
                "default": "stored",
                "description": "How a speaker's login is obtained: `stored` (per-member credential) or `sign-in` (OAuth)."
            }),
        );
        properties.insert(
            "credential".into(),
            json!({
                "type": "string",
                "description": "With `speaker_login: stored`, the credential key under `members.<member>.credentials`."
            }),
        );
    }
    if layer != LayerKind::Project {
        let mut sign_in = json!({
            "type": "object",
            "additionalProperties": false,
            "description": "Sign-in options when `speaker_login: sign-in`.",
            "properties": {
                "mode": {
                    "enum": ["authorization-code"],
                    "default": "authorization-code",
                    "description": "`authorization-code` (interactive browser sign-in)."
                },
                "scopes": {
                    "type": "array",
                    "items": {"type": "string", "minLength": 1},
                    "description": "OAuth scopes requested during sign-in."
                },
                "client_ref": {
                    "type": "string",
                    "description": "Key name of a reusable host-level OAuth client declared under global `mcp_clients.<name>`. Mutually exclusive with `client`."
                },
                "client": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["id"],
                    "description": "Company-local pre-registered OAuth client. Mutually exclusive with `client_ref`.",
                    "properties": {
                        "id": secret_reference(
                            "The identifier of a client registered with the authorization \
                             server beforehand; required when `client` is declared",
                            LayerKind::Company,
                        ),
                        "secret": secret_reference(
                            "That client's secret, only for a client that has one",
                            LayerKind::Company,
                        ),
                        "signed_return": {
                            "type": "boolean",
                            "default": false,
                            "description": "Whether this client's registration at the authorization server permits the signed return (`code id_token`)."
                        }
                    }
                },
                "accept_return_without_issuer": {
                    "type": "boolean",
                    "default": false,
                    "description": "Accept an OAuth return without RFC 9207 `iss` parameter."
                },
                "identity": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["url", "email_field"],
                    "description": "Identity lookup request for non-OpenID Provider authorization servers.",
                    "properties": {
                        "url": {"type": "string", "description": "Absolute https URL without credentials or fragment."},
                        "email_field": {"type": "string", "description": "Dot-separated JSON field path to the email address."}
                    }
                }
            }
        });
        if layer == LayerKind::Global {
            sign_in["description"] = json!("Sign in as the machine operator with a host client.");
            sign_in["required"] = json!(["client_ref"]);
            if let Some(fields) = sign_in["properties"].as_object_mut() {
                fields.remove("client");
                fields.remove("identity");
                fields.insert("client_ref".into(),json!({"type":"string","pattern":r"\S","description":"Client declared under global mcp_clients."}));
            }
        }
        properties.insert("sign_in".into(), sign_in);
    }
    let servers = match layer {
        LayerKind::Company => {
            "The MCP servers whose tools the company's agent calls, one named declaration \
             each; a declaration here replaces the machine-wide one of the same name for \
             this company."
        }
        LayerKind::Global | LayerKind::Project => {
            "The MCP servers whose tools this computer's agents call, one named declaration \
             each; a company home's declaration of the same name replaces it for that company."
        }
    };
    let mut schema = json!({
        "type": "object",
        "description": servers,
        "additionalProperties": {
            "type": "object",
            "additionalProperties": false,
            "required": ["url", "description"],
            "description": "One server, under a name following the grammar of a project slug.",
            "properties": properties
        }
    });
    if layer == LayerKind::Global {
        schema["additionalProperties"]["not"] = json!({"required":["login","sign_in"]});
    }
    schema
}

/// JSON Schema for global `mcp_clients`.
pub(super) fn mcp_clients_json_schema() -> serde_json::Value {
    let secret_ref = json!({"type": "string", "pattern": "^\\$\\{[A-Za-z_][A-Za-z0-9_]*\\}$"});
    json!({
        "type": "object",
        "description": "Reusable host-level OAuth clients available to machine and company servers via `sign_in.client_ref`.",
        "additionalProperties": {
            "type": "object",
            "additionalProperties": false,
            "required": ["issuer", "id"],
            "properties": {
                "issuer": {
                    "type": "string",
                    "description": "Required authorization server issuer URL (https, or loopback http) this host client is pinned to; sign-in refuses any other issuer before reading the secret."
                },
                "id": {
                    "type": "string",
                    "pattern": "^\\$\\{[A-Za-z_][A-Za-z0-9_]*\\}$",
                    "description": "Required ${NAME} reference into ~/.instrukt/secrets.env (set with `instrukt secrets set`)."
                },
                "secret": secret_ref,
                "description": {
                    "type": "string",
                    "description": "Optional one-line description of this shared host OAuth client."
                },
                "signed_return": {
                    "type": "boolean",
                    "default": false,
                    "description": "Whether this client's registration at the authorization server permits the signed return (`code id_token`)."
                }
            }
        }
    })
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
                ("mcp.b.login".to_owned(), Missing),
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
}
