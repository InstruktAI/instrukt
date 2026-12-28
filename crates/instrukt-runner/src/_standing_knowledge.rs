//! What a delivery to a standing session says about the knowledge published
//! when it was composed.
//!
//! The session outlives publications, and only it knows what it has read. A
//! delivery therefore states the current revision, the closure read states
//! the revision it returned, and the session compares the two.

use instrukt_core::docs::{ReadAccess, closure_revision, company_revision};
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, SessionRef, SnippetId};
use instrukt_core::state_db::rusqlite::{OptionalExtension as _, params};

use crate::state::{self, RunnerState, StateError};

const UNAVAILABLE: &str = "unavailable";

/// The paragraph that precedes the entries of every delivery to the session
/// answering `procedure` for `exact_home`.
pub(crate) fn notice(config_home: &Home, procedure: &str, exact_home: &str) -> String {
    let company = exact_home
        .strip_prefix("company:")
        .map(ProjectSlug::parse)
        .transpose();
    let of_procedure = company
        .as_ref()
        .map_err(ToString::to_string)
        .and_then(|company| {
            let access = company
                .clone()
                .map_or(ReadAccess::Full, ReadAccess::Company);
            let id = SnippetId::parse(procedure).map_err(|error| error.to_string())?;
            closure_revision(config_home, &id, &access).map_err(|error| error.to_string())
        });
    let of_company = match &company {
        Ok(Some(company)) => {
            Some(company_revision(config_home, company).map_err(|error| error.to_string()))
        }
        Ok(None) => None,
        Err(error) => Some(Err(error.to_string())),
    };
    let incomplete = of_procedure.is_err() || matches!(of_company, Some(Err(_)));

    let mut text = format!(
        "Published knowledge when this was composed\nProcedure `{procedure}`: revision {}\n",
        stated(procedure, exact_home, of_procedure)
    );
    if let Some(revision) = of_company {
        text.push_str(&format!(
            "Documents of this company: revision {}\n",
            stated(procedure, exact_home, revision)
        ));
    }
    text.push_str(&format!(
        "`instrukt docs get {procedure} --closure` states the revision it returns. Unless the last one you read in full stated the revision above and is still in front of you, read it again before handling any entry, and with it each domain and system read it names as omitted.\n"
    ));
    if exact_home.starts_with("company:") {
        text.push_str("Read a company document again before relying on it when you last read it under another revision of this company's documents.\n");
    }
    if incomplete {
        text.push_str("Where a revision is unavailable, make that read yourself. Until it succeeds, leave the work that depends on it unfinished and report the read that failed.\n");
    }
    text
}

fn stated(procedure: &str, exact_home: &str, revision: Result<String, String>) -> String {
    revision.unwrap_or_else(|error| {
        tracing::warn!(
            event = "standing_knowledge_unavailable",
            procedure,
            home = exact_home,
            error
        );
        UNAVAILABLE.to_owned()
    })
}

/// The notice for what waits to be delivered to `target`, or nothing when no
/// input waits or the session holds no standing responsibility.
pub(crate) fn for_waiting(
    state: &RunnerState,
    target: &SessionRef,
) -> Result<Option<String>, StateError> {
    let held = state
        .read(|conn, path| {
            conn.query_row(
                "SELECT procedure,exact_home FROM procedure_responsibilities
                 WHERE session=?1 AND EXISTS (
                   SELECT 1 FROM runtime_inputs
                   WHERE runtime=?2 AND session=?3 AND state='pending'
                     AND kind NOT IN ('github_mention','task','selection'))",
                params![
                    target.to_string(),
                    target.runtime.as_str(),
                    target.id.as_str()
                ],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(state::sql(path))
        })?
        .flatten();
    Ok(held.map(|(procedure, home)| notice(state.home(), &procedure, &home)))
}
