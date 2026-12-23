//! Moving sessions to what their role starts on now (`session-continuity`,
//! "A change of a role's choices"), because the role's choices changed or an
//! account they name ran out of quota or came back. Each session that follows
//! the event gets one entry in the input log, which the next delivery applies
//! by setting the session's selection. The runtime hands the conversation
//! over; the work of a run that ended on its quota is continued at once.

use instrukt_core::config::{AgentSelection, Agents, Configuration};
use instrukt_core::home::Home;
use instrukt_core::ids::{RoleName, SessionRef};
use instrukt_core::state_db::rusqlite::{OptionalExtension, Transaction, params};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::events::{
    AgentsExhausted, AgentsReconfigured, AgentsRestored, EventEnvelope, EventHome,
    ExhaustedAccount, ReferenceKind,
};
use crate::inputs::{self, Entry, InputKind, Intent};
use crate::interfaces::{AttributionScope, CompanyPorts, RoleSession, SessionBindings};
use crate::keyed::{KeyGuard, RuntimeInvocation};
use crate::runtime::{CapacityResult, RuntimeAdapter, RuntimeError, Thread};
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

impl Change {
    /// Whether the session answers a connected conversation, whose own
    /// delivery goes on with a turn that ended on its quota. Every other
    /// session of a company holds a standing responsibility.
    fn conversation(&self) -> bool {
        self.responsibility.is_none() && matches!(self.home, BindingHome::Company(_))
    }
}

/// What an event says changed.
enum Changed {
    /// What `role` starts on in the event's home.
    Role(RoleName),
    /// Whether this account can run a session.
    Account(ExhaustedAccount),
    /// This session's run ended on its quota.
    Run(SessionRef),
}

impl Changed {
    fn read(event: &EventEnvelope) -> anyhow::Result<Self> {
        let data = serde_json::Value::Object(event.data.clone());
        Ok(match event.event_type.as_str() {
            AgentsExhausted::EVENT_TYPE | AgentsRestored::EVENT_TYPE => {
                let session = event
                    .related
                    .iter()
                    .find(|related| related.kind() == ReferenceKind::Session.as_str());
                match session {
                    Some(session) => Self::Run(SessionRef::parse(session.identity())?),
                    None => Self::Account(serde_json::from_value(data)?),
                }
            }
            _ => Self::Role(serde_json::from_value::<AgentsReconfigured>(data)?.role),
        })
    }

    /// Whether `held` starts on what changed.
    fn concerns(&self, home: &Home, agents: &Agents, at: &EventHome, held: &RoleSession) -> bool {
        match self {
            Self::Role(role) => follows(agents, role, at, held),
            Self::Run(session) => held.session == *session,
            Self::Account(account) => {
                let choices = crate::agents::home_order(home, &held.home.key()).and_then(|order| {
                    Ok(agents.select(Some(held.role.as_str()), order.as_deref())?)
                });
                match choices {
                    Ok(choices) => choices.iter().any(|choice| {
                        choice.profile == account.profile
                            && account
                                .model
                                .as_ref()
                                .is_none_or(|model| *model == choice.model)
                    }),
                    // Nothing starts in this home until its accounts are
                    // repaired; the other homes' sessions follow.
                    Err(error) => {
                        tracing::warn!(event = "session_choices_unreadable", session = %held.session, %error);
                        false
                    }
                }
            }
        }
    }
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
    let changed = Changed::read(event)?;
    let config = Configuration::load_global(home)?;
    let agents = config.agents()?;
    let runtime = config.runner_runtime()?;
    let change = |held: &RoleSession, responsibility| Change {
        role: held.role.clone(),
        home: held.home.clone(),
        responsibility,
        refused_during: None,
    };
    let mut sessions: Vec<(RoleSession, Change)> = Vec::new();
    for (responsibility, held) in standing::role_sessions(state)? {
        let change = change(&held, Some(responsibility));
        sessions.push((held, change));
    }
    if let Some(work) = work {
        for held in work.role_sessions()? {
            let change = change(&held, None);
            sessions.push((held, change));
        }
    }
    if let Some(company) = company {
        for held in company.role_sessions(home)? {
            let change = change(&held, None);
            sessions.push((held, change));
        }
    }
    sessions.retain(|(held, _)| {
        held.session.runtime.as_str() == runtime.name()
            && changed.concerns(home, &agents, &event.home, held)
    });
    let id = format!("selection:{}", event.id);
    let source_at = event.time.timestamp().to_string();
    let entries = sessions
        .iter()
        .map(|(held, change)| Ok((&held.session, serde_json::to_string(change)?)))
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

/// Whether a change of `session` waits to be applied.
pub(crate) fn waits(state: &RunnerState, session: &SessionRef) -> Result<bool, StateError> {
    Ok(state
        .read(|conn, path| {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM runtime_inputs
                 WHERE runtime=?1 AND session=?2 AND kind='selection' AND state='pending')",
                params![session.runtime.as_str(), session.id.as_str()],
                |row| row.get(0),
            )
            .map_err(state::sql(path))
        })?
        .unwrap_or(false))
}

/// Whether what is addressed to `session` stays back: its last run ended on
/// its quota and the change that has it go on still waits. A message would
/// come before that run's work, and end on the same quota.
pub(crate) fn holds(
    state: &RunnerState,
    adapter: &dyn RuntimeAdapter,
    session: &SessionRef,
) -> Result<bool, SessionsError> {
    if !waits(state, session)? {
        return Ok(false);
    }
    match adapter.capacity_outcome(session) {
        Ok(outcome) => Ok(outcome.is_some_and(|outcome| {
            matches!(outcome.result, CapacityResult::QuotaExhausted { .. })
        })),
        Err(error) if error.is_gone() => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Sets the current choice on every session that has a change waiting.
pub(crate) fn apply(
    invocation: &RuntimeInvocation,
    adapter: &dyn RuntimeAdapter,
    work: Option<&dyn SessionBindings>,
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
        if let Err(error) = apply_to(invocation, &state, adapter, work, &session, now) {
            tracing::warn!(event = "session_selection_waiting", %session, %error);
        }
    }
    Ok(())
}

fn apply_to(
    invocation: &RuntimeInvocation,
    state: &RunnerState,
    adapter: &dyn RuntimeAdapter,
    work: Option<&dyn SessionBindings>,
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
    // The run whose work is to go on: read before the choice, which skips the
    // account it ended on. A settled session is done with its work.
    let ended = if change.conversation() || thread.settled || thread.active_turn().is_some() {
        None
    } else {
        match crate::agents::observe_capacity(invocation.home(), adapter, session, now) {
            Ok(ended) => ended,
            Err(error) => {
                waiting.keep(&change, &error.to_string())?;
                return Err(error);
            }
        }
    };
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
    let moved = match &ended {
        Some(ended) => {
            if let Err(error) =
                crate::keyed::verify_delivery_project(state, adapter, work, &thread, now)
            {
                waiting.keep(&change, &error.to_string())?;
                return Err(error);
            }
            go_on(state, adapter, &thread, &ended.run, &selection)?
        }
        None if runs_on(state, &thread, &selection)? => return Ok(waiting.discard()?),
        None => adapter.set_selection(session, &selection),
    };
    match moved {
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

/// Has the work of `run`, which ended on its quota, go on on `selection`.
fn go_on(
    state: &RunnerState,
    adapter: &dyn RuntimeAdapter,
    thread: &Thread,
    run: &str,
    selection: &AgentSelection,
) -> Result<Result<(), RuntimeError>, StateError> {
    let session = &thread.session;
    let origin = thread
        .recent_turns
        .iter()
        .find(|turn| turn.run_id.as_str() == run)
        .and_then(|turn| turn.origin());
    if let Some(origin) = origin {
        inputs::watch_origin(state, session, origin)?;
    }
    Ok(match adapter.continue_run(session, run, selection) {
        // The session moves all the same: what comes next starts on it. When
        // another run has begun since, that one ends first.
        Err(
            error @ (RuntimeError::Refused(_)
            | RuntimeError::MissingCapability { .. }
            | RuntimeError::Failed { .. }),
        ) => {
            tracing::warn!(event = "session_run_not_continued", %session, run, %error);
            adapter.set_selection(session, selection)
        }
        Ok(()) => {
            tracing::info!(event = "session_run_continued", %session, run, profile = %selection.profile, model = %selection.model);
            Ok(())
        }
        Err(error) => Err(error),
    })
}

/// Whether the session runs on `selection` already, by the runtime and by
/// what its binding records.
fn runs_on(
    state: &RunnerState,
    thread: &Thread,
    selection: &AgentSelection,
) -> Result<bool, StateError> {
    if thread.provider.as_deref() != Some(selection.instance.as_str())
        || thread.model.as_deref() != Some(selection.model.as_str())
    {
        return Ok(false);
    }
    let recorded: Option<String> = state
        .read(|conn, path| {
            conn.query_row(
                "SELECT json_extract(request,'$.selection') FROM runtime_bindings
                 WHERE runtime=?1 AND session=?2 AND request IS NOT NULL",
                params![thread.session.runtime.as_str(), thread.session.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(state::sql(path))
        })?
        .flatten()
        .flatten();
    Ok(recorded.is_some_and(|recorded| {
        serde_json::from_str::<AgentSelection>(&recorded).is_ok_and(|own| own == *selection)
    }))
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
