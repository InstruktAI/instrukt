//! Moving the sessions of a role to what the role starts on now
//! (`session-continuity`, "A change of a role's choices"). The event names the
//! role; each session instrukt runs for it gets one entry in the input log,
//! which the next delivery applies by setting the session's selection.
//! instrukt sets the selection only: the runtime hands the conversation over.

use instrukt_core::config::{AgentSelection, Agents, Configuration};
use instrukt_core::home::Home;
use instrukt_core::ids::{RoleName, SessionRef};
use instrukt_core::state_db::rusqlite::{OptionalExtension, Transaction, params};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::events::{AgentsReconfigured, EventEnvelope, EventHome};
use crate::inputs::{self, Entry, InputKind, Intent};
use crate::interfaces::{AttributionScope, CompanyPorts, RoleSession, SessionBindings};
use crate::keyed::{KeyGuard, RuntimeInvocation};
use crate::runtime::{RuntimeAdapter, RuntimeError};
use crate::sessions::{SessionState, SessionsError};
use crate::standing::{self, BindingHome};
use crate::state::{self, RunnerState, StateError};

/// What the entry of one session holds: whose current choice it is to get.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Change {
    role: RoleName,
    home: BindingHome,
    /// The standing responsibility the session holds, if it holds one.
    responsibility: Option<String>,
    /// The run during which the runtime did not take the change: it is asked
    /// again once that run is over.
    #[serde(default)]
    refused_during: Option<String>,
}

/// Records one entry for each session that follows `event`; returns how many.
/// Nothing reaches a runtime here.
pub(crate) fn retain(
    home: &Home,
    state: &RunnerState,
    work: Option<&dyn SessionBindings>,
    company: Option<&dyn CompanyPorts>,
    event: &EventEnvelope,
    now: Timestamp,
) -> anyhow::Result<usize> {
    let changed: AgentsReconfigured =
        serde_json::from_value(serde_json::Value::Object(event.data.clone()))?;
    let config = Configuration::load_global(home)?;
    let agents = config.agents()?;
    let runtime = config.runner_runtime()?;
    let mut sessions: Vec<(Option<String>, RoleSession)> = standing::role_sessions(state)?
        .into_iter()
        .map(|(responsibility, session)| (Some(responsibility), session))
        .collect();
    if let Some(work) = work {
        sessions.extend(work.role_sessions()?.into_iter().map(|s| (None, s)));
    }
    if let Some(company) = company {
        sessions.extend(company.role_sessions(home)?.into_iter().map(|s| (None, s)));
    }
    sessions.retain(|(_, held)| {
        held.session.runtime.as_str() == runtime.name()
            && follows(&agents, &changed.role, &event.home, held)
    });
    let id = format!("selection:{}", event.id);
    let source_at = event.time.timestamp().to_string();
    let entries = sessions
        .iter()
        .map(|(responsibility, held)| {
            let change = Change {
                role: held.role.clone(),
                home: held.home.clone(),
                responsibility: responsibility.clone(),
                refused_during: None,
            };
            Ok((&held.session, serde_json::to_string(&change)?))
        })
        .collect::<serde_json::Result<Vec<_>>>()?;
    state.write::<_, StateError>(|tx| {
        for (session, content) in &entries {
            inputs::retain(
                tx,
                session,
                &Entry {
                    id: &id,
                    kind: InputKind::Selection,
                    assignment: None,
                    source_at: Some(&source_at),
                    arrived_at: now,
                    intent: Intent::Asap,
                    content,
                },
            )?;
        }
        Ok(())
    })?;
    Ok(entries.len())
}

/// Whether `held` starts on what changed for `role` in `home`.
fn follows(agents: &Agents, role: &RoleName, home: &EventHome, held: &RoleSession) -> bool {
    let same_home = match (home, &held.home) {
        (EventHome::Company(changed), BindingHome::Company(own)) => changed == own,
        (_, own) => *home == EventHome::None && !matches!(own, BindingHome::Company(_)),
    };
    let default = role.as_str() == AgentsReconfigured::DEFAULT_ROLE
        && !agents.roles.contains_key(held.role.as_str());
    same_home && (held.role == *role || default)
}

/// A successor starts on its role's current choices, so nothing is left to
/// change on the session it follows.
pub(crate) fn discard_in(tx: &Transaction<'_>, session: &SessionRef) -> Result<(), StateError> {
    tx.execute(
        "DELETE FROM runtime_inputs WHERE runtime=?1 AND session=?2 AND kind='selection'",
        params![session.runtime.as_str(), session.id.as_str()],
    )
    .map_err(state::sql(&state::db_path(tx)))?;
    Ok(())
}

/// Sets the current choice on every session that has a change waiting.
pub(crate) fn apply(
    invocation: &RuntimeInvocation,
    adapter: &dyn RuntimeAdapter,
    now: Timestamp,
) -> Result<(), SessionsError> {
    let state = RunnerState::new(invocation.home());
    let sessions = state
        .read(|conn, path| {
            conn.prepare(
                "SELECT DISTINCT runtime || ':' || session FROM runtime_inputs
                 WHERE runtime=?1 AND kind='selection' AND state='pending'",
            )
            .and_then(|mut query| {
                query
                    .query_map([adapter.runtime_name()], |row| row.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()
            })
            .map_err(state::sql(path))
        })?
        .unwrap_or_default();
    for session in sessions {
        let session =
            SessionRef::parse(&session).map_err(|e| SessionsError::Refused(e.to_string()))?;
        if let Err(error) = apply_to(invocation, &state, adapter, &session, now) {
            tracing::warn!(event = "session_selection_waiting", %session, %error);
        }
    }
    Ok(())
}

fn apply_to(
    invocation: &RuntimeInvocation,
    state: &RunnerState,
    adapter: &dyn RuntimeAdapter,
    session: &SessionRef,
    now: Timestamp,
) -> Result<(), SessionsError> {
    let _guard = KeyGuard::claim(invocation, adapter, &format!("input:{session}"), None, now)?;
    // The choice is made now, so the newest entry stands for all of them.
    let Some((id, content)) = newest(state, session)? else {
        return Ok(());
    };
    let refused = |error: serde_json::Error| SessionsError::Refused(error.to_string());
    let change: Change = serde_json::from_str(&content).map_err(refused)?;
    let waiting = Waiting { state, session, id };
    let thread = match adapter.read_state(session) {
        Ok(thread) if thread.state() != SessionState::Gone => thread,
        Ok(_) => return Ok(waiting.discard()?),
        Err(error) if error.is_gone() => return Ok(waiting.discard()?),
        Err(error) => {
            waiting.keep(&change, &error.to_string())?;
            return Err(error.into());
        }
    };
    let run = thread.run_id.clone().unwrap_or_default();
    let at_rest = matches!(
        thread.state(),
        SessionState::InputReady | SessionState::EndedFailed
    );
    if !at_rest && change.refused_during.as_ref() == Some(&run) {
        return Ok(());
    }
    let held = RoleSession {
        session: session.clone(),
        role: change.role.clone(),
        home: change.home.clone(),
    };
    let selection =
        match current_choice(state, adapter, change.responsibility.as_deref(), &held, now) {
            Ok(selection) => selection,
            Err(error) => {
                waiting.keep(&change, &error.to_string())?;
                return Err(error);
            }
        };
    match adapter.set_selection(session, &selection) {
        Ok(()) => {
            waiting.applied(&selection, now)?;
            crate::interfaces::record_session_attribution(
                invocation.attribution(),
                invocation.home(),
                held.session,
                held.role,
                Some(&selection),
                match held.home {
                    BindingHome::Project(project) => AttributionScope::Project(project),
                    BindingHome::Company(company) => AttributionScope::Company(company),
                    BindingHome::Platform => AttributionScope::Platform,
                },
                now,
            );
            tracing::info!(event = "session_selection_changed", %session, role = %change.role, profile = %selection.profile, model = %selection.model);
            Ok(())
        }
        Err(error) if error.is_gone() => Ok(waiting.discard()?),
        Err(error @ (RuntimeError::Refused(_) | RuntimeError::MissingCapability { .. })) => {
            waiting.refused(&error)?;
            Err(error.into())
        }
        Err(error) => {
            let change = Change {
                refused_during: Some(run),
                ..change
            };
            waiting.keep(&change, &error.to_string())?;
            Err(error.into())
        }
    }
}

/// What a new session in `held`'s place would start on now.
fn current_choice(
    state: &RunnerState,
    adapter: &dyn RuntimeAdapter,
    responsibility: Option<&str>,
    held: &RoleSession,
    now: Timestamp,
) -> Result<AgentSelection, SessionsError> {
    let home = state.home();
    let standing = responsibility
        .map(|responsibility| standing::current_candidates(state, adapter, responsibility, held))
        .transpose()?
        .flatten();
    let candidates = match standing {
        Some(candidates) => candidates,
        None => Configuration::load_global(home)?.agents()?.select(
            Some(held.role.as_str()),
            crate::agents::home_order(home, &held.home.key())?.as_deref(),
        )?,
    };
    crate::agents::select(
        home,
        &candidates,
        adapter.last_snapshot().as_ref().map(|s| &s.snapshot),
        now,
    )
}

/// The change waiting for `session`, as its entry's ID and content. Earlier
/// entries go: the newest stands for them, and one is kept per session.
fn newest(
    state: &RunnerState,
    session: &SessionRef,
) -> Result<Option<(String, String)>, StateError> {
    state.write(|tx| {
        let path = state::db_path(tx);
        let found: Option<(String, String, i64)> = tx
            .query_row(
                "SELECT input_id,content,rowid FROM runtime_inputs
                 WHERE runtime=?1 AND session=?2 AND kind='selection' AND state='pending'
                 ORDER BY rowid DESC LIMIT 1",
                params![session.runtime.as_str(), session.id.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(state::sql(&path))?;
        if let Some((_, _, rowid)) = &found {
            tx.execute(
                "DELETE FROM runtime_inputs
                 WHERE runtime=?1 AND session=?2 AND kind='selection' AND rowid<?3",
                params![session.runtime.as_str(), session.id.as_str(), rowid],
            )
            .map_err(state::sql(&path))?;
        }
        Ok(found.map(|(id, content, _)| (id, content)))
    })
}

/// The entry of one session's waiting change. An entry written after it was
/// read is never touched: the next delivery applies it.
struct Waiting<'a> {
    state: &'a RunnerState,
    session: &'a SessionRef,
    id: String,
}

impl Waiting<'_> {
    /// Keeps the change waiting, with why it was not made.
    fn keep(&self, change: &Change, why: &str) -> Result<(), StateError> {
        self.state.write(|tx| {
            let path = state::db_path(tx);
            let content = serde_json::to_string(change).map_err(|e| state::invalid(&path, e))?;
            tx.execute(
                "UPDATE runtime_inputs SET content=?4,failure=?5
                 WHERE runtime=?1 AND session=?2 AND input_id=?3",
                params![
                    self.session.runtime.as_str(),
                    self.session.id.as_str(),
                    self.id,
                    content,
                    why
                ],
            )
            .map_err(state::sql(&path))?;
            Ok(())
        })
    }

    /// The session is archived or deleted: nothing is left to change.
    fn discard(&self) -> Result<(), StateError> {
        self.state.write(|tx| {
            tx.execute(
                "DELETE FROM runtime_inputs WHERE runtime=?1 AND session=?2 AND input_id=?3",
                params![
                    self.session.runtime.as_str(),
                    self.session.id.as_str(),
                    self.id
                ],
            )
            .map_err(state::sql(&state::db_path(tx)))?;
            Ok(())
        })
    }

    /// The runtime can never make this change: the session keeps what it runs
    /// on, and `instrukt events status` shows why.
    fn refused(&self, error: &RuntimeError) -> Result<(), StateError> {
        self.state.write(|tx| {
            tx.execute(
                "UPDATE runtime_inputs SET state='set_aside',watch_run=0,failure=?4
                 WHERE runtime=?1 AND session=?2 AND input_id=?3",
                params![
                    self.session.runtime.as_str(),
                    self.session.id.as_str(),
                    self.id,
                    format!("{} keeps its selection: {error}", self.session)
                ],
            )
            .map_err(state::sql(&state::db_path(tx)))?;
            Ok(())
        })
    }

    /// The session runs on `selection`: its binding records it, so that what
    /// reads the binding later reads what the session runs on.
    fn applied(&self, selection: &AgentSelection, now: Timestamp) -> Result<(), StateError> {
        self.state.write(|tx| {
            let path = state::db_path(tx);
            let selection =
                serde_json::to_string(selection).map_err(|e| state::invalid(&path, e))?;
            tx.execute(
                "UPDATE runtime_inputs SET state='entered',watch_run=0,failure=NULL,accepted_at=?4,evidence_at=?4,evidence_source=?5
                 WHERE runtime=?1 AND session=?2 AND input_id=?3",
                params![
                    self.session.runtime.as_str(),
                    self.session.id.as_str(),
                    self.id,
                    now.to_string(),
                    format!("{} adapter acceptance", self.session.runtime)
                ],
            )
            .map_err(state::sql(&path))?;
            tx.execute(
                "UPDATE runtime_bindings SET request=json_set(request,'$.selection',json(?3))
                 WHERE runtime=?1 AND session=?2 AND request IS NOT NULL",
                params![
                    self.session.runtime.as_str(),
                    self.session.to_string(),
                    selection
                ],
            )
            .map_err(state::sql(&path))?;
            Ok(())
        })
    }
}
