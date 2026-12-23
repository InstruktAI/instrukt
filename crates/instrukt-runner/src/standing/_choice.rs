//! The standing sessions that run a role, and what a responsibility's session
//! starts on now.
use std::path::{Path, PathBuf};

use instrukt_core::config::AgentSelection;
use instrukt_core::ids::{RoleName, SessionRef};
use instrukt_core::index::IndexEntry;
use instrukt_core::state_db::rusqlite::{OptionalExtension, params};

use super::BindingHome;
use crate::interfaces::RoleSession;
use crate::runtime::RuntimeAdapter;
use crate::sessions::SessionsError;
use crate::state::{self, RunnerState, StateError};

/// Every responsibility's current session with its assigned role. One whose
/// record names no usable role or home is left out and logged.
pub(crate) fn role_sessions(state: &RunnerState) -> Result<Vec<(String, RoleSession)>, StateError> {
    let rows = state
        .read(|conn, path| {
            conn.prepare(
                "SELECT responsibility,exact_home,declaration,session FROM procedure_responsibilities
                 WHERE session IS NOT NULL ORDER BY responsibility",
            )
            .and_then(|mut query| {
                query
                    .query_map([], |row| {
                        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                    })?
                    .collect::<Result<Vec<(String, String, String, String)>, _>>()
            })
            .map_err(state::sql(path))
        })?
        .unwrap_or_default();
    Ok(rows
        .into_iter()
        .filter_map(|(responsibility, home, declaration, session)| {
            match role_session(&home, &declaration, &session) {
                Ok(found) => Some((responsibility, found)),
                Err(error) => {
                    tracing::warn!(event = "standing_role_unreadable", responsibility, session, %error);
                    None
                }
            }
        })
        .collect())
}

fn role_session(
    home: &str,
    declaration: &str,
    session: &str,
) -> Result<RoleSession, SessionsError> {
    let refused = |error: String| SessionsError::Refused(error);
    let declaration: IndexEntry =
        serde_json::from_str(declaration).map_err(|e| refused(e.to_string()))?;
    let role = declaration
        .role
        .ok_or_else(|| refused("the assignment names no role".into()))?;
    Ok(RoleSession {
        session: SessionRef::parse(session).map_err(|e| refused(e.to_string()))?,
        role: RoleName::parse(&role).map_err(|e| refused(e.to_string()))?,
        home: BindingHome::from_key(home)?,
    })
}

/// The candidates a new session of `responsibility` takes now, in order, as
/// `role` in `home`: by everything it was asked so far.
pub(super) fn candidates_in(
    state: &RunnerState,
    adapter: &dyn RuntimeAdapter,
    responsibility: &str,
    role: Option<&str>,
    home: &str,
    root: &Path,
) -> Result<Vec<AgentSelection>, SessionsError> {
    let asked = super::asked_envelopes(state, responsibility)?;
    super::standing_candidates(
        &super::execution_config(state.home(), home, root)?,
        adapter,
        role,
        crate::agents::home_order(state.home(), home)?.as_deref(),
        &super::review_makers(root, asked.iter().map(String::as_str)),
    )
}

/// The candidates a new session of `responsibility` takes now, in order, when
/// `session` is still its session.
pub(crate) fn current_candidates(
    state: &RunnerState,
    adapter: &dyn RuntimeAdapter,
    responsibility: &str,
    held: &RoleSession,
) -> Result<Option<Vec<AgentSelection>>, SessionsError> {
    let root: Option<String> = state
        .read(|conn, path| {
            conn.query_row(
                "SELECT checkout FROM procedure_responsibilities WHERE responsibility=?1 AND session=?2",
                params![responsibility, held.session.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(state::sql(path))
        })?
        .flatten();
    root.map(|root| {
        candidates_in(
            state,
            adapter,
            responsibility,
            Some(held.role.as_str()),
            &held.home.key(),
            &PathBuf::from(root),
        )
    })
    .transpose()
}
