//! Agents' access to declared MCP servers (`mcp-access`): which declarations
//! a caller sees, whose login a call carries, and the call itself over the
//! network.
//!
//! The rules choose whose login a call needs; one [`LoginSource`] obtains it.
//! The call path, the visibility rules and the removal of resolved values
//! from output never depend on where a login comes from.

mod _client;
mod _discover;
mod _http;
mod _id_token;
mod _issuer_proof;
mod _logins;
mod _oauth;
mod _obo;
mod _operation;
pub use _operation::{Access, Operation};
mod _registrations;
mod _sign_in_store;
mod _tokens;

use std::collections::BTreeMap;

use instrukt_core::config::{ConfigError, Configuration, LayerKind, McpServer, SpeakerLogin};
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, SessionRef};
use instrukt_core::state_db::StateDbError;
use jiff::Timestamp;
use serde_json::Value;

pub use _client::{CALL_TOOL, INITIALIZE, INITIALIZED, LIST_TOOLS, PROTOCOL_VERSIONS, Tool};
pub use _discover::{DiscoveryReport, JWT_BEARER_GRANT_TYPE, discover, discover_metered};
pub use _issuer_proof::sanitize_oauth_error_code;
pub use _logins::StoredLogins;
pub use _oauth::{IngressCheckReport, SignOut, check_ingress, sign_out};
pub use _obo::{OboContext, SignInMode, authorize_obo};
pub use _registrations::{
    HostClientView, ServerRegistrationHint, list_company_clients, list_host_clients,
    server_registration_hint,
};
pub use _sign_in_store::{
    SignInResponseMode, SignInReturnEntry, SignInStore, SignInStoreError, StoreOutcome,
};

#[derive(Debug, thiserror::Error)]
pub enum McpError {
    #[error("{0}")]
    Operation(String),
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    State(#[from] StateDbError),
    #[error("no MCP server `{name}` for this caller; it sees: {seen}")]
    UnknownServer { name: String, seen: String },
    #[error(
        "--company {asked} names another company than this session works for ({own}); a session sees its own company's servers"
    )]
    OtherCompany { asked: String, own: String },
    #[error(
        "--company is the local operator's, outside any session; this session sees the servers of its own scope"
    )]
    CompanyFromSession,
    #[error(
        "the call is refused: speaker {speaker} has no `{credential}` login of their own in company {company}"
    )]
    MissingSpeakerLogin {
        speaker: String,
        credential: String,
        company: String,
    },
    #[error(
        "the call is refused: company {company} declares no login of its own for MCP server `{server}`, and nobody is asking"
    )]
    MissingCompanyLogin { server: String, company: String },
    #[error(
        "the call is refused: this session works in company {company}'s home and no binding records it as that company's session yet; retry once the runner has recorded it"
    )]
    Unbound { company: String },
    #[error(
        "the call is refused: the speaker of this session's current turn cannot be established: {cause}"
    )]
    Turn { cause: String },
    #[error("MCP server `{server}` at {url} cannot be reached: {cause}")]
    Unreachable {
        server: String,
        url: String,
        cause: String,
    },
    #[error("MCP server `{server}` reports a failure: {cause}")]
    Server { server: String, cause: String },
    #[error("MCP server `{server}` rejected the login (HTTP 401): {cause}")]
    Unauthorized { server: String, cause: String },
    #[error("the on-behalf-of call is refused: {cause}")]
    OboUnauthorized { cause: String },
    #[error("the on-behalf-of call is refused: `{raw}` is not a valid canonical email address")]
    OboInvalidEmail { raw: String },
    #[error(
        "the on-behalf-of call is refused: target member {target} has no usable login for MCP server `{server}` in company {company}; they must sign in or have a login configured first"
    )]
    OboMissingLogin {
        target: String,
        server: String,
        company: String,
    },
}

/// Where a server a caller sees is declared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// The machine's global layer.
    Machine,
    /// A company home.
    Company(ProjectSlug),
}

/// A server a caller sees.
#[derive(Debug, Clone)]
pub struct Visible {
    pub server: McpServer,
    pub origin: Origin,
}

/// The caller of `instrukt mcp`, as the runtime's caller identity and the
/// runner's recorded assignment establish it.
#[derive(Debug, Clone, Default)]
pub struct Caller {
    /// The calling session; `None` for the local operator.
    pub session: Option<SessionRef>,
    /// The company home the session's recorded assignment names.
    pub company: Option<ProjectSlug>,
}

/// The person whose addressed message started the calling session's
/// current turn, as the runner recorded them with that message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Speaker {
    /// The company whose conversation the turn belongs to, as the runner
    /// recorded the conversation.
    pub company: ProjectSlug,
    /// Their identity on the connector.
    pub identity: Option<String>,
    /// Their name as the provider gave it.
    pub name: String,
    /// Their email address as the provider gave it.
    pub email: Option<String>,
    /// Whether the provider reported this speaker as a workspace administrator.
    pub is_admin: bool,
    /// Whether this turn's conversation is a direct message.
    pub is_direct: bool,
    /// The connector delivering this conversation (e.g., `"slack"`).
    pub connector: Option<String>,
    /// The conversation id on that connector.
    pub conversation: Option<String>,
    /// The addressed message id that started this turn.
    pub message: Option<String>,
}

impl std::fmt::Display for Speaker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.email {
            Some(email) => write!(f, "{} <{email}>", self.name),
            None => write!(f, "{} (no email address recorded)", self.name),
        }
    }
}

/// Whose login a call needs, as the rules decide it.
#[derive(Debug, Clone, Copy)]
pub enum Need<'a> {
    /// The speaker's own login: the value of `credential` in their member
    /// entry of `company`.
    Speaker {
        company: &'a ProjectSlug,
        speaker: &'a Speaker,
        credential: &'a str,
    },
    /// The company's own login, referenced by `reference`.
    Company {
        company: &'a ProjectSlug,
        reference: &'a str,
    },
    /// The machine's own login, referenced by `reference`.
    Machine { reference: &'a str },
}

/// A login a call carries: its value, and how output names it in place of
/// that value.
#[derive(Clone)]
pub struct Login {
    pub value: String,
    pub label: String,
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Login")
            .field("label", &self.label)
            .finish_non_exhaustive()
    }
}

/// Where a call obtains the login the rules ask for.
pub trait LoginSource {
    /// The login `need` asks for, or the refusal naming what is missing.
    fn login(&self, need: Need<'_>) -> Result<Login, McpError>;
}

/// What a caller sees: the scope, its servers by name and, for a session
/// answering a person, that person.
#[derive(Debug, Clone)]
pub struct View {
    /// The company whose servers the caller sees; `None` for the machine.
    pub company: Option<ProjectSlug>,
    pub servers: BTreeMap<ProjectSlug, Visible>,
    /// The speaker of the calling session's current turn, once established.
    pub speaker: Option<Speaker>,
    /// Host-made outside-call meter for OAuth / DCR / identity probes.
    pub meter: Option<instrukt_outside::CallMeter>,
    /// Caller label attributed to OAuth / DCR / identity probes made from this view.
    pub caller: String,
}

/// What `caller`, with `--company` given as `asked`, sees.
pub fn view(home: &Home, caller: &Caller, asked: Option<&ProjectSlug>) -> Result<View, McpError> {
    let company = match (&caller.session, &caller.company, asked) {
        (Some(_), Some(own), Some(asked)) if asked != own => {
            return Err(McpError::OtherCompany {
                asked: asked.to_string(),
                own: own.to_string(),
            });
        }
        (Some(_), Some(own), _) => Some(own.clone()),
        (Some(_), None, Some(_)) => return Err(McpError::CompanyFromSession),
        (Some(_), None, None) | (None, _, None) => None,
        (None, _, Some(asked)) => Some(asked.clone()),
    };
    let machine = Configuration::load_global(home)?.mcp_servers(LayerKind::Global)?;
    let Some(company) = company else {
        return Ok(View {
            company: None,
            servers: machine
                .into_iter()
                .map(|(name, server)| {
                    (
                        name,
                        Visible {
                            server,
                            origin: Origin::Machine,
                        },
                    )
                })
                .collect(),
            speaker: None,
            meter: None,
            caller: "mcp.oauth".to_owned(),
        });
    };
    let own = Configuration::load_company(home, &company)?.mcp_servers(LayerKind::Company)?;
    let mut servers: BTreeMap<ProjectSlug, Visible> = own
        .into_iter()
        .map(|(name, server)| {
            (
                name,
                Visible {
                    server,
                    origin: Origin::Company(company.clone()),
                },
            )
        })
        .collect();
    // A machine-wide server that carries a login is offered to a company's
    // work only when the company declares it itself, which replaces it.
    for (name, server) in machine {
        if server.is_open() && !servers.contains_key(&name) {
            servers.insert(
                name,
                Visible {
                    server,
                    origin: Origin::Machine,
                },
            );
        }
    }
    Ok(View {
        company: Some(company),
        servers,
        speaker: None,
        meter: None,
        caller: "mcp.oauth".to_owned(),
    })
}

/// Only a ready login permits a request. Authorization links belong solely on the caller's output.
pub enum CallLogin {
    Ready(ReadyLogin),
    Consent(Consent),
}

pub enum Consent {
    Authorize(String),
    Pending,
    Exchanging,
}

pub struct ReadyLogin {
    pub scrub: Scrub,
    authorization: Option<String>,
    grant: Option<_oauth::Grant>,
}

impl ReadyLogin {
    fn stored(login: Option<Login>) -> CallLogin {
        CallLogin::Ready(Self {
            authorization: login.as_ref().map(|l| l.value.clone()),
            scrub: Scrub::new(login),
            grant: None,
        })
    }

    /// Check the removal fence immediately before sending, outside the transport.
    pub fn authorization(&self, home: &Home) -> Result<Option<&str>, McpError> {
        if let Some(grant) = &self.grant {
            grant.check(home)?;
        }
        Ok(self.authorization.as_deref())
    }

    pub fn signed_in(&self) -> bool {
        self.grant.is_some()
    }
}

impl View {
    pub fn with_meter(
        mut self,
        meter: instrukt_outside::CallMeter,
        caller: impl Into<String>,
    ) -> Self {
        self.meter = Some(meter);
        self.caller = caller.into();
        self
    }
    /// The server named `name`, or the refusal naming those this caller
    /// sees.
    pub fn server(&self, name: &str) -> Result<&Visible, McpError> {
        ProjectSlug::parse(name)
            .ok()
            .and_then(|slug| self.servers.get(&slug))
            .ok_or_else(|| McpError::UnknownServer {
                name: name.to_owned(),
                seen: if self.servers.is_empty() {
                    "none".to_owned()
                } else {
                    self.servers
                        .keys()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                },
            })
    }

    /// The login a call to `visible` carries, obtained from `source`;
    /// `None` for an open server.
    pub fn login(
        &self,
        visible: &Visible,
        source: &dyn LoginSource,
    ) -> Result<Option<Login>, McpError> {
        let server = &visible.server;
        let need = match (
            &visible.origin,
            server.speaker_login,
            &server.credential,
            &self.speaker,
        ) {
            (Origin::Company(company), SpeakerLogin::Stored, Some(credential), Some(speaker)) => {
                Need::Speaker {
                    company,
                    speaker,
                    credential,
                }
            }
            (Origin::Company(company), SpeakerLogin::Stored, Some(_), None)
            | (Origin::Company(company), SpeakerLogin::SignIn, _, None) => match &server.login {
                Some(reference) => Need::Company { company, reference },
                None => {
                    return Err(McpError::MissingCompanyLogin {
                        server: server.name.to_string(),
                        company: company.to_string(),
                    });
                }
            },
            // A call that has a speaker never carries the machine's login;
            // a speaker is only ever seen in a company's view, which offers
            // no machine-wide server that carries one.
            (Origin::Machine, ..) if server.sign_in.is_some() => {
                return Err(McpError::Server {
                    server: server.name.to_string(),
                    cause: "machine sign-in requires OAuth login resolution".into(),
                });
            }
            (Origin::Machine, _, None, None) => match &server.login {
                Some(reference) => Need::Machine { reference },
                None => return Ok(None),
            },
            _ => return Ok(None),
        };
        source.login(need).map(Some)
    }

    /// Resolve a call's login and scrub list, supporting both stored credentials
    /// and `speaker_login: sign-in`.
    ///
    /// `rejected_authorization` identifies the login the server just
    /// refused with HTTP 401, on a retry; a cached sign-in login other than
    /// that one is used as it is, since another call may already have renewed it.
    pub fn resolve_call_login(
        &self,
        home: &Home,
        visible: &Visible,
        rejected_authorization: Option<&ReadyLogin>,
        now: Timestamp,
    ) -> Result<CallLogin, McpError> {
        self.resolve_call_login_for(
            home,
            visible,
            self.speaker.as_ref(),
            SignInMode::Interactive,
            rejected_authorization,
            now,
        )
    }

    /// Resolve a call's login and scrub list for an explicit `target_speaker`
    /// and [`SignInMode`]. Under [`SignInMode::ExistingOnly`] (admin `--obo`),
    /// never falls back to administrator or company credentials and never
    /// starts interactive sign-in.
    pub fn resolve_call_login_for(
        &self,
        home: &Home,
        visible: &Visible,
        target_speaker: Option<&Speaker>,
        mode: SignInMode,
        rejected_authorization: Option<&ReadyLogin>,
        now: Timestamp,
    ) -> Result<CallLogin, McpError> {
        if visible.server.is_open() {
            return Ok(ReadyLogin::stored(None));
        }
        let owner = match (&visible.origin, target_speaker) {
            (Origin::Company(company), Some(speaker))
                if visible.server.speaker_login == SpeakerLogin::SignIn =>
            {
                Some(_oauth::Owner::Company(company, speaker))
            }
            (Origin::Machine, None)
                if visible.server.sign_in.is_some()
                    && self.company.is_none()
                    && mode == SignInMode::Interactive =>
            {
                Some(_oauth::Owner::Operator)
            }
            _ => None,
        };
        if let Some(owner) = owner {
            return _oauth::resolve_sign_in_login(_oauth::ResolveSignInRequest {
                home,
                owner,
                server: &visible.server,
                mode,
                rejected: rejected_authorization,
                now,
                meter: self.meter.as_ref(),
                caller: self.caller.as_str(),
            });
        }
        if let (Origin::Company(company), SpeakerLogin::Stored, Some(credential), Some(speaker)) = (
            &visible.origin,
            visible.server.speaker_login,
            &visible.server.credential,
            target_speaker,
        ) {
            let login = StoredLogins::new(home)
                .login(Need::Speaker {
                    company,
                    speaker,
                    credential,
                })
                .map_err(|err| match err {
                    McpError::MissingSpeakerLogin { .. } if mode == SignInMode::ExistingOnly => {
                        McpError::OboMissingLogin {
                            target: speaker
                                .email
                                .clone()
                                .unwrap_or_else(|| speaker.name.clone()),
                            server: visible.server.name.to_string(),
                            company: company.to_string(),
                        }
                    }
                    other => other,
                })?;
            return Ok(ReadyLogin::stored(Some(login)));
        }
        if mode == SignInMode::ExistingOnly {
            return Ok(ReadyLogin::stored(None));
        }
        let login = self.login(visible, &StoredLogins::new(home))?;
        Ok(ReadyLogin::stored(login))
    }
}

/// A connection target: the server's name for messages, its address and
/// the login its requests carry.
pub struct Target<'a> {
    pub name: &'a str,
    pub url: &'a str,
    pub authorization: Option<&'a str>,
    pub meter: Option<&'a instrukt_outside::CallMeter>,
    pub caller: &'a str,
}

/// The server's tool catalog.
pub fn list_tools(target: &Target<'_>) -> Result<Vec<Tool>, McpError> {
    _client::list_tools(target)
}

/// The result of calling `tool` with `arguments`.
pub fn call(target: &Target<'_>, tool: &str, arguments: Value) -> Result<Value, McpError> {
    _client::call(target, tool, arguments)
}

/// How deep JSON text inside JSON strings is followed.
const JSON_NESTING: usize = 8;

/// Removes every resolved login value from what a server returned before
/// it is printed or logged, naming the login in its place.
#[derive(Debug, Default)]
pub struct Scrub {
    logins: Vec<Login>,
}

impl Scrub {
    pub fn merge(mut self, other: Self) -> Self {
        self.logins.extend(other.logins);
        self
    }

    pub fn new(logins: impl IntoIterator<Item = Login>) -> Self {
        Self {
            logins: logins
                .into_iter()
                .filter(|login| !login.value.is_empty())
                .collect(),
        }
    }

    /// `text` with every occurrence of a login value replaced by its label:
    /// as written, and inside every JSON string in it, whatever valid JSON
    /// spelling the value has there, Unicode and mixed escapes included. JSON
    /// text inside a JSON string is decoded the same way down to
    /// `JSON_NESTING` levels; a value nested deeper is replaced only where
    /// it is written as itself.
    pub fn text(&self, text: &str) -> String {
        self.within(text, JSON_NESTING)
    }

    fn within(&self, text: &str, depth: usize) -> String {
        let plain = self.logins.iter().fold(text.to_owned(), |text, login| {
            text.replace(login.value.as_str(), &login.label)
        });
        if depth == 0 {
            return plain;
        }
        let bytes = plain.as_bytes();
        let mut out = String::with_capacity(plain.len());
        let (mut at, mut copied) = (0, 0);
        while at < bytes.len() {
            if bytes[at] != b'"' {
                at += 1;
                continue;
            }
            let mut end = at + 1;
            while end < bytes.len() && bytes[end] != b'"' {
                end += if bytes[end] == b'\\' { 2 } else { 1 };
            }
            if end >= bytes.len() {
                break;
            }
            // A JSON string literal: its decoded content is scrubbed, and the
            // literal is written again when that removed something.
            if let Ok(decoded) = serde_json::from_str::<String>(&plain[at..=end]) {
                let scrubbed = self.within(&decoded, depth - 1);
                if scrubbed != decoded {
                    out.push_str(&plain[copied..at]);
                    out.push_str(&serde_json::to_string(&scrubbed).unwrap_or_default());
                    copied = end + 1;
                }
            }
            at = end + 1;
        }
        out.push_str(&plain[copied..]);
        out
    }

    /// `value` with every login value in its strings and keys replaced.
    pub fn json(&self, value: Value) -> Value {
        match value {
            Value::String(text) => Value::String(self.text(&text)),
            Value::Array(items) => Value::Array(items.into_iter().map(|v| self.json(v)).collect()),
            Value::Object(entries) => Value::Object(
                entries
                    .into_iter()
                    .map(|(key, value)| (self.text(&key), self.json(value)))
                    .collect(),
            ),
            other => other,
        }
    }
}
