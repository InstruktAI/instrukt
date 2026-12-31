//! A company's own signed-in login (`sign_in.company_account`): completing a
//! return for unattended work, what an administrator sees of it, and the
//! request for attention when it needs consent.

use instrukt_core::config::McpServer;
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::state_db::rusqlite::{Connection, OptionalExtension, params};
use instrukt_core::state_db::{StateCredentialKey, StateDb, StateDbError, StateRead};
use jiff::Timestamp;
use serde::Serialize;

use super::{ClaimedReturn, McpError, PendingSignIn, SignInStore, complete_claimed_return};
use crate::events::{EmissionContext, EventHomeOwner, OperatorAttentionRequested};
use crate::mcp::CallLogin;
use crate::standing::BindingHome;
use crate::state::{RunnerState, StateError};
use crate::transport::EventScope;

/// The command that requests a link for a company's own login.
pub(in crate::mcp) fn sign_in_command(company: &str, server: &str) -> String {
    format!("instrukt mcp sign-in {server} --company {company} --company-login")
}

/// What stands between a company and its own login to a server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CompanyLoginState {
    SignedIn {
        account: String,
        signed_in_at: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        renewed_at: Option<String>,
    },
    /// A link is open, or its return is being completed.
    Pending {
        expires_at: String,
    },
    Needed {
        command: String,
    },
}

/// How the latest sign-in ended when it did not complete.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnfinishedSignIn {
    pub ended: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CompanyLoginStatus {
    #[serde(flatten)]
    pub state: CompanyLoginState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_sign_in: Option<UnfinishedSignIn>,
}

/// The state of `company`'s own login to `server`; `None` when the server
/// declares no account for the company. Reads no credential.
pub(in crate::mcp) fn company_login_status(
    home: &Home,
    company: &ProjectSlug,
    server: &McpServer,
    now: Timestamp,
) -> Result<Option<CompanyLoginStatus>, McpError> {
    let Some(account) = server.company_account() else {
        return Ok(None);
    };
    let needed = CompanyLoginState::Needed {
        command: sign_in_command(company.as_str(), server.name.as_str()),
    };
    let Some(read) = StateRead::open(home)? else {
        return Ok(Some(CompanyLoginStatus {
            state: needed,
            last_sign_in: None,
        }));
    };
    let (conn, path) = (read.conn(), read.path());
    let signed_in = conn
        .query_row(
            "SELECT account, signed_in_at, renewed_at FROM mcp_logins
             WHERE company = ?1 AND person = '' AND server = ?2 AND resource = ?3 AND account = ?4",
            params![
                company.as_str(),
                server.name.as_str(),
                server.url.as_str(),
                account
            ],
            |r| {
                Ok(CompanyLoginState::SignedIn {
                    account: r.get(0)?,
                    signed_in_at: r.get(1)?,
                    renewed_at: r.get(2)?,
                })
            },
        )
        .optional()
        .map_err(StateDbError::sqlite(path))?;
    if let Some(state) = signed_in {
        return Ok(Some(CompanyLoginStatus {
            state,
            last_sign_in: None,
        }));
    }
    // A link issued for another account or address can no longer complete.
    let latest: Option<(String, String, Option<String>, bool)> = conn
        .query_row(
            "SELECT state, expires_at, failure, resource = ?3 AND account IS ?4
             FROM mcp_sign_ins WHERE company = ?1 AND person = '' AND server = ?2
             ORDER BY julianday(created_at) DESC, rowid DESC LIMIT 1",
            params![
                company.as_str(),
                server.name.as_str(),
                server.url.as_str(),
                account
            ],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(StateDbError::sqlite(path))?;
    let (state, last_sign_in) = match latest {
        Some((state, expires_at, cause, current))
            if matches!(state.as_str(), "open" | "exchanging") =>
        {
            let lapsed = expires_at
                .parse::<Timestamp>()
                .is_ok_and(|expiry| expiry <= now);
            if current && !lapsed {
                (CompanyLoginState::Pending { expires_at }, None)
            } else {
                let ended = if lapsed { "expired" } else { "superseded" };
                (
                    needed,
                    Some(UnfinishedSignIn {
                        ended: ended.to_owned(),
                        cause,
                    }),
                )
            }
        }
        Some((state, _, cause, _)) if state != "completed" => (
            needed,
            Some(UnfinishedSignIn {
                ended: state,
                cause,
            }),
        ),
        _ => (needed, None),
    };
    Ok(Some(CompanyLoginStatus {
        state,
        last_sign_in,
    }))
}

/// Ask for operator attention because unattended work met a company login that
/// needs consent. One need is one occurrence: it lasts from the sign-in that
/// last completed until the next one does, however often a link is cancelled
/// in between.
pub(in crate::mcp) fn request_company_sign_in_attention(
    home: &Home,
    company: &ProjectSlug,
    server: &str,
    now: Timestamp,
) -> Result<(), StateError> {
    let source = instrukt_core::machine::machine_id(home)
        .map(|id| id.to_string())
        .unwrap_or_else(|_| "local-computer".to_owned());
    let context = EmissionContext {
        source,
        time: now,
        project_owner: EventHomeOwner::Unresolved,
        caller_session: None,
    };
    RunnerState::new(home).write(|tx| {
        let path = crate::state::db_path(tx);
        let since = last_completed_generation(tx, company, server)
            .map_err(crate::state::sql(&path))?
            .map_or_else(|| "never".to_owned(), |generation| format!("g{generation}"));
        let envelope = OperatorAttentionRequested {
            session: None,
            role: None,
            home: Some(BindingHome::Company(company.clone())),
            episode: format!("mcp-company-login:{company}:{server}:{since}"),
            summary: format!(
                "Company {company} needs to sign in to MCP server `{server}`. Request a link with `{}`.",
                sign_in_command(company.as_str(), server)
            ),
            run_id: None,
            deep_link: None,
            computer_name: None,
        }
        .envelope(&context)
        .map_err(|error| crate::state::invalid(&path, error))?;
        crate::event_log::record_on(tx, &envelope, EventScope::Local, now)?;
        Ok(())
    })
}

fn last_completed_generation(
    conn: &Connection,
    company: &ProjectSlug,
    server: &str,
) -> instrukt_core::state_db::rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT MAX(generation) FROM mcp_sign_ins
         WHERE company = ?1 AND person = '' AND server = ?2 AND state = 'completed'",
        params![company.as_str(), server],
        |r| r.get(0),
    )
}

/// Complete a return that reached the store before the runner took it. A
/// company's call starts no sign-in: without a return the need stands.
pub(super) fn complete_waiting_return(
    home: &Home,
    store: &SignInStore,
    generation: i64,
    request: ClaimedReturn<'_>,
) -> Result<CallLogin, McpError> {
    let login_key = request.login_key;
    let needed = || login_key.sign_in_needed();
    let state_key = StateCredentialKey::load(home)?;
    let load = || -> Result<Option<PendingSignIn>, McpError> {
        let mut db = StateDb::open(home)?;
        let path = db.path().to_path_buf();
        db.write::<_, StateDbError>(|tx| {
            login_key.expire(tx, &path, Timestamp::now(), None)?;
            PendingSignIn::load_existing(
                tx,
                &path,
                login_key.company,
                login_key.person,
                login_key.server,
                &state_key,
            )
        })?
        .transpose()
        .map_err(|cause| login_key.error(&cause))
    };
    let completing =
        || login_key.error("the company's sign-in is being completed; repeat the call shortly");
    let Some(pending) = load()? else {
        return Err(needed());
    };
    if pending.exchanging {
        return Err(completing());
    }
    let entry = store
        .claim(&pending.state_digest)
        .map_err(|_| login_key.error("could not claim the sign-in return"))?;
    let Some(entry) = entry else {
        // The runner may have taken the return since the row was read.
        return Err(match load()? {
            Some(current) if !current.exchanging => needed(),
            _ => completing(),
        });
    };
    let return_id = request.registration.return_id.clone();
    let login = complete_claimed_return(home, request, &pending, entry)?;
    Ok(login_key.ready(generation, &return_id, login, false))
}
