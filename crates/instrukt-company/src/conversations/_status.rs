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
    pub(super) fn as_str(self) -> &'static str {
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

/// Record a connector's connection state for `instrukt events status`.
pub fn connector_state(
    home: &Home,
    company: &ProjectSlug,
    connector: &str,
    status: ConnectionState,
    failure: Option<&str>,
) -> Result<(), ConversationError> {
    RunnerState::new(home).write::<_, StateError>(|tx| {
        tx.execute(
            "INSERT INTO connector_states VALUES (?1,?2,?3,?4,?5)
             ON CONFLICT(company,connector) DO UPDATE SET
                state=excluded.state,
                failure=excluded.failure,
                updated_at=excluded.updated_at",
            params![
                company.as_str(),
                connector,
                status.as_str(),
                failure,
                Timestamp::now().to_string()
            ],
        )
        .map_err(state::sql(&state::db_path(tx)))?;
        Ok(())
    })?;
    Ok(())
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
    connector: &str,
    role: &str,
    agents: Option<&Agents>,
    global: Option<&serde_yaml_ng::Value>,
) -> Option<String> {
    instrukt_core::config::connector_nats_finding(home, company, global)
        .or_else(|| {
            instrukt_core::config::connector_role_procedure_finding(
                home, company, connector, role, agents,
            )
        })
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
    let mut connectors = state
        .read(|conn, path| {
            let mut q = conn
                .prepare(
                    "SELECT company,connector,state,failure FROM connector_states
                     ORDER BY company,connector",
                )
                .map_err(state::sql(path))?;
            q.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })
            .map_err(state::sql(path))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(state::sql(path))
        })?
        .unwrap_or_default()
        .into_iter()
        .map(|(company, connector, state_str, failure)| {
            let state = ConnectionState::parse(&state_str).ok_or_else(|| {
                ConversationError::Refused(format!("unknown connection state `{state_str}`"))
            })?;
            let live = hosted.contains(&(company.clone(), connector.clone()));
            let combined = failure
                .or_else(|| {
                    watermark_failures
                        .get(&(company.clone(), connector.clone()))
                        .cloned()
                })
                .map(FailureStatus::Cause);
            Ok(ConnectorStatus {
                company,
                connector,
                state: if live {
                    state
                } else {
                    ConnectionState::Stopped
                },
                failure: combined,
            })
        })
        .collect::<Result<Vec<_>, ConversationError>>()?;
    let agents = Agents::load(home).ok();
    let global = inspect_layer(home, &Layer::Global)
        .ok()
        .and_then(|view| view.value().cloned());
    for (company, declared) in demand(home)? {
        let local_failure = local_connector_finding(
            home,
            &company,
            &declared.key,
            declared.role.as_str(),
            agents.as_ref(),
            global.as_ref(),
        )
        .map(FailureStatus::Cause);
        let watermark_failure = watermark_failures
            .get(&(company.to_string(), declared.key.clone()))
            .cloned()
            .map(FailureStatus::Cause);
        if let Some(known) = connectors
            .iter_mut()
            .find(|known| known.company == company.as_str() && known.connector == declared.key)
        {
            if local_failure.is_some() && known.state == ConnectionState::Stopped {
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
/// runner hosts has its connection state unavailable, one none hosts stays
/// stopped, and the conversations and failures stored in the state database
/// are unavailable while local configuration findings still surface.
fn unavailable(
    home: &Home,
    hosted: &[(String, String)],
    finding: String,
) -> Result<Status, ConversationError> {
    let agents = Agents::load(home).ok();
    let global = inspect_layer(home, &Layer::Global)
        .ok()
        .and_then(|view| view.value().cloned());
    let mut connectors = demand(home)?
        .into_iter()
        .map(|(company, declared)| {
            let live = hosted.contains(&(company.to_string(), declared.key.clone()));
            let configured = local_connector_finding(
                home,
                &company,
                &declared.key,
                declared.role.as_str(),
                agents.as_ref(),
                global.as_ref(),
            );
            ConnectorStatus {
                company: company.to_string(),
                connector: declared.key,
                state: if live {
                    ConnectionState::Unavailable
                } else {
                    ConnectionState::Stopped
                },
                failure: Some(configured.map_or(FailureStatus::Unavailable, FailureStatus::Cause)),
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
