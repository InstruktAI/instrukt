//! Resolve runner-owned standing and scheduled assignment evidence.
use instrukt_core::{
    capabilities::Assignment,
    home::Home,
    ids::{ProjectSlug, RoleName, SessionRef, SnippetId},
    state_db::{StateDbError, StateRead},
};

fn standing_assignment(
    db: &StateRead,
    caller: &SessionRef,
) -> Result<Option<Assignment>, StateDbError> {
    // The third branch admits each start this runner recorded for the caller
    // before its responsibility records that start's session; distinct
    // standing assignments among all branches still conflict below.
    let mut stmt = db.conn().prepare("SELECT semantic_key,exact_home,checkout,declaration,procedure FROM procedure_responsibilities WHERE session=?1 UNION ALL SELECT g.semantic_key,r.exact_home,json_extract(g.request,'$.checkout'),g.declaration,r.procedure FROM procedure_generations g JOIN procedure_responsibilities r ON r.responsibility=g.responsibility WHERE g.session=?1 UNION ALL SELECT p.semantic_key,p.exact_home,p.checkout,p.declaration,p.procedure FROM runtime_bindings b JOIN procedure_responsibilities p ON p.semantic_key=b.semantic_key WHERE b.runtime=?2 AND b.session=?1 AND p.session IS NULL").map_err(StateDbError::sqlite(db.path()))?;
    let rows = stmt
        .query_map(
            instrukt_core::state_db::rusqlite::params![caller.to_string(), caller.runtime.as_str()],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            },
        )
        .map_err(StateDbError::sqlite(db.path()))?;
    let mut found = None;
    for row in rows {
        let (key, exact_home, checkout, declaration, procedure) =
            row.map_err(StateDbError::sqlite(db.path()))?;
        let declaration: serde_json::Value = serde_json::from_str(&declaration)
            .map_err(|e| StateDbError::invalid(db.path(), format!("standing key {key}: {e}")))?;
        let role=declaration["role"].as_str().filter(|s|!s.is_empty()).ok_or_else(||StateDbError::invalid(db.path(),format!("standing key {key} lost its initialized role; recover its assignment evidence")))?;
        let project = exact_home.strip_prefix("project:").map(str::to_owned);
        let company = exact_home
            .strip_prefix("company:")
            .map(|name| {
                ProjectSlug::parse(name)
                    .map_err(|e| StateDbError::invalid(db.path(), e.to_string()))
            })
            .transpose()?;
        if exact_home != "platform" && project.is_none() && company.is_none() {
            return Err(StateDbError::invalid(
                db.path(),
                format!("standing key {key} has an unresolved home"),
            ));
        }
        let assignment = Assignment {
            worker: false,
            role: RoleName::parse(role)
                .map_err(|e| StateDbError::invalid(db.path(), e.to_string()))?,
            project: project
                .map(|slug| {
                    ProjectSlug::parse(&slug)
                        .map_err(|e| StateDbError::invalid(db.path(), e.to_string()))
                })
                .transpose()?,
            procedure: Some(
                SnippetId::parse(&procedure)
                    .map_err(|e| StateDbError::invalid(db.path(), e.to_string()))?,
            ),
            todo: None,
            workspace: Some(checkout.into()),
            key,
            platform: exact_home == "platform",
            company,
            dispatcher: None,
        };
        if found.as_ref().is_some_and(|a| a != &assignment) {
            return Err(StateDbError::invalid(
                db.path(),
                "conflicting standing assignments; recover the standing key",
            ));
        }
        found = Some(assignment);
    }
    Ok(found)
}

/// A start this runner recorded for a caller's native session: the semantic
/// key it started, the session that start replaces, and the worktree the
/// runtime placed it in once known. A reused native session carries one per
/// key it was started for, such as each attempt of the same assignment. An
/// owner that has not yet recorded the session (or still names the replaced
/// one) decides from these facts whether the caller is the start of its
/// object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedStart {
    pub semantic_key: String,
    pub replaced_session: Option<String>,
    pub worktree: Option<String>,
}

fn feedback_assignment(
    home: &Home,
    db: &StateRead,
    caller: &SessionRef,
) -> Result<Option<Assignment>, StateDbError> {
    let mut stmt = db
        .conn()
        .prepare(
            "SELECT semantic_key, kind, project, checkout
             FROM runtime_bindings
             WHERE runtime=?1 AND session=?2
               AND (kind='feedback' OR semantic_key LIKE 'instrukt:feedback:%')",
        )
        .map_err(StateDbError::sqlite(db.path()))?;
    let rows = stmt
        .query_map(
            instrukt_core::state_db::rusqlite::params![caller.runtime.as_str(), caller.to_string()],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        )
        .map_err(StateDbError::sqlite(db.path()))?;
    let platform_dir = home.platform_dir();
    let mut found = None;
    for row in rows {
        let (key, kind, project, checkout) = row.map_err(StateDbError::sqlite(db.path()))?;
        if kind != crate::keyed::FEEDBACK_KIND || !crate::keyed::is_valid_feedback_key(&key) {
            return Err(StateDbError::invalid(
                db.path(),
                format!("feedback start `{key}` has incomplete or invalid identity evidence"),
            ));
        }
        if project.is_some() {
            return Err(StateDbError::invalid(
                db.path(),
                format!("feedback start `{key}` unexpectedly records project scope"),
            ));
        }
        if std::path::Path::new(&checkout) != platform_dir.as_path() {
            return Err(StateDbError::invalid(
                db.path(),
                format!(
                    "feedback start `{key}` checkout `{checkout}` does not match the platform home"
                ),
            ));
        }
        let assignment = Assignment {
            worker: false,
            role: RoleName::parse(instrukt_core::config::FEEDBACK_CURATOR_ROLE)
                .map_err(|e| StateDbError::invalid(db.path(), e.to_string()))?,
            project: None,
            procedure: Some(
                SnippetId::parse(crate::keyed::FEEDBACK_CURATION_PROCEDURE)
                    .map_err(|e| StateDbError::invalid(db.path(), e.to_string()))?,
            ),
            todo: None,
            workspace: Some(checkout.into()),
            key,
            platform: true,
            company: None,
            dispatcher: None,
        };
        if found.as_ref().is_some_and(|a| a != &assignment) {
            return Err(StateDbError::invalid(
                db.path(),
                "conflicting feedback assignments; recover the feedback start",
            ));
        }
        found = Some(assignment);
    }
    Ok(found)
}

/// Every start this runner recorded for the caller's native session, and
/// whether one of them is a work, standing or feedback start that must yield an
/// assignment. Which start carries the assignment is the owning lookup's
/// decision. Both facts come from one read: the starts handed to the
/// [`WorkLookup`] are exactly those the lost-assignment check counts. The
/// standing, company and feedback lookups read their own state separately.
fn recorded_starts(
    db: &StateRead,
    caller: &SessionRef,
) -> Result<(Vec<RecordedStart>, bool), StateDbError> {
    let mut stmt = db
        .conn()
        .prepare("SELECT semantic_key,replaced_session,worktree,kind IN ('todo','work','task','standing','feedback') FROM runtime_bindings WHERE runtime=?1 AND session=?2")
        .map_err(StateDbError::sqlite(db.path()))?;
    let rows = stmt
        .query_map(
            instrukt_core::state_db::rusqlite::params![caller.runtime.as_str(), caller.to_string()],
            |r| {
                Ok((
                    RecordedStart {
                        semantic_key: r.get(0)?,
                        replaced_session: r.get(1)?,
                        worktree: r.get(2)?,
                    },
                    r.get::<_, bool>(3)?,
                ))
            },
        )
        .map_err(StateDbError::sqlite(db.path()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(StateDbError::sqlite(db.path()))?;
    let known = rows.iter().any(|(_, known)| *known);
    Ok((rows.into_iter().map(|(start, _)| start).collect(), known))
}

/// Work owns its bindings and the precedence among their attempts; runner
/// composes those facts with its own standing/start records and supplies
/// every start it recorded for the caller, reading through the one reader
/// resolution opened.
pub type WorkLookup =
    fn(&StateRead, &SessionRef, &[RecordedStart]) -> Result<Option<Assignment>, StateDbError>;
/// The company owns its conversation sessions' bindings, as work owns its
/// own: the assignment of a session one of its conversations bound.
pub type CompanyLookup =
    fn(&Home, &StateRead, &SessionRef) -> Result<Option<Assignment>, StateDbError>;

/// The caller's recorded assignment. The state database is opened once, as
/// found, whatever version from its baseline on it holds, with the store
/// access of `home`'s opening; nothing is migrated and no lock is taken
/// (`project/instrukt/spec/feature/work/state-database`). Every lookup reads
/// only what every version from the baseline on holds unchanged.
pub fn resolve(
    home: &Home,
    caller: &SessionRef,
    work: WorkLookup,
    company: CompanyLookup,
) -> Result<Option<Assignment>, StateDbError> {
    let Some(db) = StateRead::open_as_found(home)? else {
        return Ok(None);
    };
    let (starts, known) = recorded_starts(&db, caller)?;
    let work = work(&db, caller, &starts)?;
    let standing = match standing_assignment(&db, caller)? {
        Some(standing) => Some(standing),
        None => company(home, &db, caller)?,
    };
    let feedback = feedback_assignment(home, &db, caller)?;
    if work.is_some() && standing.is_some() {
        return Err(StateDbError::invalid(
            &home.state_db_file(),
            format!(
                "{caller} has conflicting work and standing assignments; recover its binding/standing key"
            ),
        ));
    }
    if feedback.is_some() && (work.is_some() || standing.is_some()) {
        return Err(StateDbError::invalid(
            &home.state_db_file(),
            format!(
                "{caller} has conflicting feedback and work/standing assignments; recover its binding"
            ),
        ));
    }
    let assignment = work.or(standing).or(feedback);
    if assignment.is_none() && known {
        return Err(StateDbError::invalid(
            &home.state_db_file(),
            format!(
                "{caller} has a known start but lost its assignment; recover the affected binding/attempt or standing key"
            ),
        ));
    }
    Ok(assignment)
}
