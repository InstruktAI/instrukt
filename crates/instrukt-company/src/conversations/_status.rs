//! Connector and conversation status as reported to the operator.
use std::collections::BTreeMap;

use instrukt_core::config::{Agents, Layer, inspect_layer};
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::state_db::rusqlite::params;
use instrukt_runner::state::{self, RunnerState, StateError};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::_intake::demand;
use super::ConversationError;

/// A connector's connection state, as `instrukt events status` shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConnectionState {
    Connecting,
    Connected,
    Failed,
    Stopped,
    /// A connector a running runner hosts, while the state database that
    /// records its connection cannot be read. Never recorded.
    Unavailable,
}
impl ConnectionState {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Connecting => "connecting",
            Self::Connected => "connected",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
            Self::Unavailable => "unavailable",
        }
    }
    pub(super) fn parse(text: &str) -> Option<Self> {
        [
            Self::Connecting,
            Self::Connected,
            Self::Failed,
            Self::Stopped,
        ]
        .into_iter()
        .find(|state| state.as_str() == text)
    }
}

/// A failure as `instrukt events status` shows it: its cause, shown as the
/// cause's text, or unavailable while the state database that records it
/// cannot be read, shown as `{"unavailable": true}`. No failure is `None`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "ShownFailure", try_from = "ShownFailure")]
pub enum FailureStatus {
    Cause(String),
    Unavailable,
}
impl FailureStatus {
    /// The cause, when it is known.
    pub fn cause(&self) -> Option<&str> {
        match self {
            Self::Cause(cause) => Some(cause),
            Self::Unavailable => None,
        }
    }
}

/// The shown form of a [`FailureStatus`].
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum ShownFailure {
    Cause(String),
    Unavailable { unavailable: bool },
}
impl From<FailureStatus> for ShownFailure {
    fn from(failure: FailureStatus) -> Self {
        match failure {
            FailureStatus::Cause(cause) => Self::Cause(cause),
            FailureStatus::Unavailable => Self::Unavailable { unavailable: true },
        }
    }
}
impl TryFrom<ShownFailure> for FailureStatus {
    type Error = &'static str;
    fn try_from(shown: ShownFailure) -> Result<Self, Self::Error> {
        match shown {
            ShownFailure::Cause(cause) => Ok(Self::Cause(cause)),
            ShownFailure::Unavailable { unavailable: true } => Ok(Self::Unavailable),
            ShownFailure::Unavailable { unavailable: false } => {
                Err("an unavailable failure is shown as {\"unavailable\": true}")
            }
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ConnectorStatus {
    pub company: String,
    pub connector: String,
    pub state: ConnectionState,
    pub failure: Option<FailureStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tunnel_route: Option<String>,
}

fn website_tunnel_route(declared: &instrukt_core::config::DeclaredConnector) -> Option<String> {
    if declared.kind != crate::website_chat::WEBSITE {
        return None;
    }
    let port = declared
        .entry
        .get("listen_port")
        .and_then(|v| v.as_u64())
        .and_then(|n| u16::try_from(n).ok())?;
    Some(crate::website_chat::derived_tunnel_route(
        &declared.key,
        port,
    ))
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ConversationStatus {
    pub company: String,
    pub connector: String,
    pub conversation: String,
    pub pending_messages: i64,
    /// Every outstanding failure with its cause: of observing a conversation,
    /// of delivering or reading a message, or of terminal failure within the
    /// 7-day visibility window.
    pub failures: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Status {
    pub connectors: Vec<ConnectorStatus>,
    /// The conversations with pending work or failures; `None` while the
    /// state database that records them cannot be read.
    pub conversations: Option<Vec<ConversationStatus>>,
    /// Why the state database cannot be read, while it cannot: the
    /// conversations, the failures and a hosted connector's connection
    /// state are then unavailable
    /// (`project/instrukt/spec/feature/company/conversations`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_database: Option<String>,
}

fn local_connector_finding(
    home: &Home,
    company: &ProjectSlug,
    declared: &instrukt_core::config::DeclaredConnector,
    agents: Option<&Agents>,
    global: Option<&serde_yaml_ng::Value>,
    admitted: Option<&instrukt_core::config::Admitted>,
) -> Option<String> {
    if let Some(nats) = instrukt_core::config::connector_nats_finding(home, company, global) {
        return Some(nats.message);
    }
    if declared.admit == instrukt_core::config::ConnectorAdmit::PublicVisitors {
        if let Some(admitted_company) = admitted.and_then(|a| a.company(company))
            && let Err(problems) = super::_visitor::evaluate_visitor_prerequisites(
                home,
                admitted_company,
                &declared.key,
            )
        {
            return Some(problems.join("; "));
        }
        return None;
    }
    instrukt_core::config::connector_role_procedure_finding(
        home,
        company,
        &declared.key,
        declared.role.as_str(),
        agents,
    )
    .map(|finding| finding.message)
}

/// Connection states, conversations with pending turns, and their outstanding
/// failures with their cause; no conversation text or credentials. A connector
/// the running runner does not host is stopped, whatever an earlier run
/// recorded for it, and a declared connector no run ever hosted is listed as
/// stopped too.
pub fn status(home: &Home) -> Result<Status, ConversationError> {
    status_at(home, Timestamp::now())
}

pub fn status_at(home: &Home, now: Timestamp) -> Result<Status, ConversationError> {
    let state = RunnerState::new(home);
    let hosted = instrukt_runner::runner::hosted(home);
    if let Some(finding) = unreadable(&state)? {
        return unavailable(home, &hosted, finding);
    }
    let watermark_failures: BTreeMap<(String, String), String> = state
        .read(|conn, path| {
            let mut q = conn
                .prepare(
                    "SELECT company,connector,failure FROM connector_watermarks
                     WHERE failure IS NOT NULL",
                )
                .map_err(state::sql(path))?;
            q.query_map([], |r| {
                Ok((
                    (r.get::<_, String>(0)?, r.get::<_, String>(1)?),
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(state::sql(path))?
            .collect::<Result<BTreeMap<_, _>, _>>()
            .map_err(state::sql(path))
        })?
        .unwrap_or_default();
    let mut connectors: Vec<ConnectorStatus> = hosted
        .into_iter()
        .map(|entry| {
            let state = ConnectionState::parse(&entry.state).ok_or_else(|| {
                ConversationError::Refused(format!("unknown connection state `{}`", entry.state))
            })?;
            let combined = entry
                .failure
                .or_else(|| {
                    watermark_failures
                        .get(&(entry.company.clone(), entry.connector.clone()))
                        .cloned()
                })
                .map(FailureStatus::Cause);
            Ok(ConnectorStatus {
                company: entry.company,
                connector: entry.connector,
                state,
                failure: combined,
                tunnel_route: None,
            })
        })
        .collect::<Result<Vec<_>, ConversationError>>()?;
    let agents = Agents::load(home).ok();
    let global = inspect_layer(home, &Layer::Global)
        .ok()
        .and_then(|view| view.value().cloned());
    let admitted = instrukt_core::config::Admitted::load(home)
        .ok()
        .map(|loaded| loaded.generation);
    for (company, declared) in demand(home)? {
        let local_failure = local_connector_finding(
            home,
            &company,
            &declared,
            agents.as_ref(),
            global.as_ref(),
            admitted.as_ref(),
        )
        .map(FailureStatus::Cause);
        let watermark_failure = watermark_failures
            .get(&(company.to_string(), declared.key.clone()))
            .cloned()
            .map(FailureStatus::Cause);
        let route = website_tunnel_route(&declared);
        if let Some(known) = connectors
            .iter_mut()
            .find(|known| known.company == company.as_str() && known.connector == declared.key)
        {
            known.tunnel_route = route;
            if local_failure.is_some()
                && (known.state == ConnectionState::Stopped
                    || declared.admit == instrukt_core::config::ConnectorAdmit::PublicVisitors)
            {
                known.failure = local_failure;
            } else if known.failure.is_none() && watermark_failure.is_some() {
                known.failure = watermark_failure;
            }
        } else {
            connectors.push(ConnectorStatus {
                company: company.to_string(),
                connector: declared.key,
                state: ConnectionState::Stopped,
                failure: local_failure.or(watermark_failure),
                tunnel_route: route,
            });
        }
    }
    connectors.sort_by(|a, b| (&a.company, &a.connector).cmp(&(&b.company, &b.connector)));
    let terminal_cutoff = format!("{:.9}", now - jiff::SignedDuration::from_hours(7 * 24));
    let rows = state
        .read(|conn, path| {
            let mut q = conn
                .prepare(
                    "WITH addresses AS (
                        SELECT company,connector,conversation FROM connected_conversations
                        UNION
                        SELECT company,connector,conversation FROM conversation_turns
                     )
                     SELECT a.company,
                            a.connector,
                            a.conversation,
                            (SELECT count(*) FROM conversation_turns t
                             WHERE t.company=a.company AND t.connector=a.connector
                               AND t.conversation=a.conversation AND t.settled_at IS NULL),
                            (SELECT json_group_array(f) FROM (
                                SELECT failure AS f FROM connected_conversations c
                                WHERE c.company=a.company AND c.connector=a.connector
                                  AND c.conversation=a.conversation AND failure IS NOT NULL
                                UNION ALL
                                SELECT failure FROM conversation_turns t
                                WHERE t.company=a.company AND t.connector=a.connector
                                  AND t.conversation=a.conversation AND t.failure IS NOT NULL
                                  AND (t.settled_at IS NULL OR julianday(t.settled_at) >= julianday(?1))
                            ))
                     FROM addresses a
                     ORDER BY a.company,a.connector,a.conversation",
                )
                .map_err(state::sql(path))?;
            q.query_map(params![terminal_cutoff], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })
            .map_err(state::sql(path))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(state::sql(path))
        })?
        .unwrap_or_default();
    let mut conversations = Vec::new();
    for (company, connector, conversation, pending_messages, failures) in rows {
        let failures: Vec<String> = serde_json::from_str(&failures)?;
        if pending_messages > 0 || !failures.is_empty() {
            conversations.push(ConversationStatus {
                company,
                connector,
                conversation,
                pending_messages,
                failures,
            });
        }
    }
    Ok(Status {
        connectors,
        conversations: Some(conversations),
        state_database: None,
    })
}

/// Why the state database cannot be read for status: its schema is one this
/// build does not read (older, below its baseline, or newer). `None` when it
/// reads.
fn unreadable(state: &RunnerState) -> Result<Option<String>, ConversationError> {
    match state.read(|_, _| Ok(())) {
        Ok(_) => Ok(None),
        Err(StateError::Db(
            error @ (instrukt_core::state_db::StateDbError::Behind { .. }
            | instrukt_core::state_db::StateDbError::Older { .. }
            | instrukt_core::state_db::StateDbError::Newer { .. }),
        )) => Ok(Some(error.to_string())),
        Err(error) => Err(error.into()),
    }
}

/// Status while the state database cannot be read: a connector a running
/// runner hosts reports its live connection state and failure from
/// `state/runner-hosts.json` (with `FailureStatus::Unavailable` when live
/// failure is absent because DB-only watermark failures are unreadable), one
/// none hosts stays stopped, and the conversations stored in the state
/// database are unavailable while local configuration findings still surface.
fn unavailable(
    home: &Home,
    hosted: &[instrukt_runner::runner::HostedConnector],
    finding: String,
) -> Result<Status, ConversationError> {
    let agents = Agents::load(home).ok();
    let global = inspect_layer(home, &Layer::Global)
        .ok()
        .and_then(|view| view.value().cloned());
    let admitted = instrukt_core::config::Admitted::load(home)
        .ok()
        .map(|loaded| loaded.generation);
    let mut connectors = demand(home)?
        .into_iter()
        .map(|(company, declared)| {
            let live = hosted
                .iter()
                .find(|entry| entry.company == company.as_str() && entry.connector == declared.key);
            let configured = local_connector_finding(
                home,
                &company,
                &declared,
                agents.as_ref(),
                global.as_ref(),
                admitted.as_ref(),
            );
            let route = website_tunnel_route(&declared);
            match live {
                Some(entry) => ConnectorStatus {
                    company: company.to_string(),
                    connector: declared.key,
                    state: ConnectionState::parse(&entry.state)
                        .unwrap_or(ConnectionState::Unavailable),
                    failure: Some(
                        entry
                            .failure
                            .clone()
                            .or(configured)
                            .map_or(FailureStatus::Unavailable, FailureStatus::Cause),
                    ),
                    tunnel_route: route,
                },
                None => ConnectorStatus {
                    company: company.to_string(),
                    connector: declared.key,
                    state: ConnectionState::Stopped,
                    failure: Some(
                        configured.map_or(FailureStatus::Unavailable, FailureStatus::Cause),
                    ),
                    tunnel_route: route,
                },
            }
        })
        .collect::<Vec<_>>();
    connectors.sort_by(|a, b| (&a.company, &a.connector).cmp(&(&b.company, &b.connector)));
    Ok(Status {
        connectors,
        conversations: None,
        state_database: Some(finding),
    })
}
