//! Whether this computer can do a project's work
//! (`project/instrukt/spec/feature/runner/build-computers`, "Readiness for a
//! project"). An agent finds out by doing it, and names the files that state
//! what the project needs. This module keeps the result and compares those
//! files; what they say is the agent's to judge.

use std::collections::BTreeMap;
use std::path::Path;

use instrukt_core::git::{self, GitError};
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug, SessionRef};
use instrukt_core::machine;
use instrukt_core::state_db::rusqlite::{Transaction, params};
use jiff::{SignedDuration, Timestamp};

use crate::event_log;
use crate::events::{BuildReadinessOwed, EmissionContext, EventHomeOwner};
use crate::state::{self, RunnerState, StateError};

/// How long a check may go without a result before the next todo asks for
/// it again. The agent that was at it, or waits for its owner, is the one
/// that is asked.
const UNANSWERED: SignedDuration = SignedDuration::from_hours(6);

/// What is known of one project on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Standing {
    pub project: ProjectSlug,
    pub verdict: Verdict,
    pub at: Timestamp,
    /// The session that found out.
    pub session: Option<SessionRef>,
    /// The commit it was found at.
    pub commit: Option<CommitSha>,
    /// The files that state the project's needs, with what they held.
    needs: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Ready,
    NotReady {
        reason: String,
    },
    /// An agent is finding out.
    Checking,
}

/// A result as the agent that found it reports it, from the checkout it
/// worked in.
#[derive(Debug, Clone)]
pub struct Found<'a> {
    pub project: &'a ProjectSlug,
    /// `None` when the computer is ready.
    pub obstacle: Option<&'a str>,
    /// The checkout it worked in; `None` when it could not get the code.
    pub checkout: Option<&'a Path>,
    /// The files that state the project's needs, from the checkout's root.
    pub needs: &'a [String],
    pub session: Option<&'a SessionRef>,
}

#[derive(Debug, thiserror::Error)]
pub enum ReadinessError {
    #[error(transparent)]
    State(#[from] StateError),
    #[error(transparent)]
    Git(#[from] GitError),
    #[error(transparent)]
    Machine(#[from] machine::MachineError),
    #[error("cannot describe the owed check: {0}")]
    Event(#[from] crate::events::EnvelopeError),
    #[error("`{0}` is not in the commit the checkout is at")]
    NoSuchFile(String),
    #[error("name at least one file that states what the project needs")]
    NoNeeds,
    #[error("the checkout names no commit: {0}")]
    NoCommit(String),
}

/// What `reference` holds at `path`, a file or a folder.
fn content(root: &Path, reference: &str, path: &str) -> Result<Option<String>, GitError> {
    let object = format!("{reference}:{path}");
    if !git::succeeds(root, ["rev-parse", "--verify", "--quiet", &object])? {
        return Ok(None);
    }
    Ok(Some(
        git::run(root, ["rev-parse", &object])?.trim().to_owned(),
    ))
}

/// Keeps what an agent found, in place of what was known. The files it names
/// are what the result depends on: once the project's code holds others, the
/// result no longer stands.
pub fn record(home: &Home, found: &Found<'_>, now: Timestamp) -> Result<(), ReadinessError> {
    let mut needs = BTreeMap::new();
    let commit = match found.checkout {
        Some(checkout) if !found.needs.is_empty() => {
            for path in found.needs {
                let held = content(checkout, "HEAD", path)?
                    .ok_or_else(|| ReadinessError::NoSuchFile(path.clone()))?;
                needs.insert(path.clone(), held);
            }
            let head = git::run(checkout, ["rev-parse", "HEAD"])?;
            let commit = CommitSha::parse(head.trim())
                .map_err(|error| ReadinessError::NoCommit(error.to_string()))?;
            Some(commit)
        }
        None if found.obstacle.is_some() => None,
        _ => return Err(ReadinessError::NoNeeds),
    };
    let standing = Standing {
        project: found.project.clone(),
        verdict: found
            .obstacle
            .map_or(Verdict::Ready, |reason| Verdict::NotReady {
                reason: reason.to_owned(),
            }),
        at: now,
        session: found.session.cloned(),
        commit,
        needs,
    };
    RunnerState::new(home).write::<_, StateError>(|tx| save(tx, &standing))?;
    Ok(())
}

fn save(tx: &Transaction<'_>, standing: &Standing) -> Result<(), StateError> {
    let path = state::db_path(tx);
    let (verdict, reason) = match &standing.verdict {
        Verdict::Ready => ("ready", None),
        Verdict::NotReady { reason } => ("not_ready", Some(reason)),
        Verdict::Checking => ("checking", None),
    };
    let needs = serde_json::to_string(&standing.needs).map_err(|e| state::invalid(&path, e))?;
    tx.execute(
        "INSERT OR REPLACE INTO build_readiness
             (project, verdict, reason, at, session, checked_commit, needs)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            standing.project.as_str(),
            verdict,
            reason,
            standing.at.to_string(),
            standing.session.as_ref().map(ToString::to_string),
            standing.commit.as_ref().map(CommitSha::as_str),
            needs
        ],
    )
    .map_err(state::sql(&path))?;
    Ok(())
}

/// Everything known on this computer, by project.
pub fn all(home: &Home) -> Result<Vec<Standing>, StateError> {
    let read = RunnerState::new(home).read(|conn, path| {
        let sql = state::sql(path);
        let mut statement = conn
            .prepare(
                "SELECT project, verdict, reason, at, session, checked_commit, needs
                 FROM build_readiness ORDER BY project",
            )
            .map_err(&sql)?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, String>(6)?,
                ))
            })
            .map_err(&sql)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(&sql)?;
        rows.into_iter()
            .map(|(project, verdict, reason, at, session, commit, needs)| {
                Ok(Standing {
                    project: ProjectSlug::parse(&project).map_err(|e| state::invalid(path, e))?,
                    verdict: match verdict.as_str() {
                        "ready" => Verdict::Ready,
                        "checking" => Verdict::Checking,
                        _ => Verdict::NotReady {
                            reason: reason.unwrap_or_default(),
                        },
                    },
                    at: at.parse().map_err(|e| state::invalid(path, e))?,
                    session: session
                        .map(|s| SessionRef::parse(&s).map_err(|e| state::invalid(path, e)))
                        .transpose()?,
                    commit: commit
                        .map(|c| CommitSha::parse(&c).map_err(|e| state::invalid(path, e)))
                        .transpose()?,
                    needs: serde_json::from_str(&needs).map_err(|e| state::invalid(path, e))?,
                })
            })
            .collect::<Result<Vec<_>, StateError>>()
    })?;
    Ok(read.unwrap_or_default())
}

impl Standing {
    /// Whether `reference` in `root` still states the needs this was found
    /// with. A check under way has none to compare.
    pub fn is_current(&self, root: &Path, reference: &str) -> Result<bool, GitError> {
        for (path, held) in &self.needs {
            if content(root, reference, path)?.as_ref() != Some(held) {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// What is known of `project` for the code `reference` names in `root`.
/// Without a checkout there is only a check under way, or one that failed to
/// get the code. A check that brought no result in time counts for nothing.
pub fn current(
    home: &Home,
    project: &ProjectSlug,
    code: Option<(&Path, &str)>,
    now: Timestamp,
) -> Result<Option<Verdict>, ReadinessError> {
    let Some(standing) = all(home)?.into_iter().find(|s| s.project == *project) else {
        return Ok(None);
    };
    if standing.verdict == Verdict::Checking && now.duration_since(standing.at) >= UNANSWERED {
        return Ok(None);
    }
    let current = match code {
        Some((root, reference)) => standing.is_current(root, reference)?,
        // Nothing to compare: the check goes on, or could not get the code.
        None => standing.needs.is_empty(),
    };
    Ok(current.then_some(standing.verdict))
}

/// Has an agent on this computer find out whether it can do the work of
/// `project`, also when one was asked before.
pub fn request(
    home: &Home,
    project: &ProjectSlug,
    repository: Option<&str>,
    reason: &str,
    now: Timestamp,
) -> Result<(), ReadinessError> {
    let context = EmissionContext {
        source: machine::machine_id(home)?.to_string(),
        time: now,
        project_owner: EventHomeOwner::None,
        caller_session: None,
    };
    let owed = BuildReadinessOwed {
        project: project.clone(),
        repository: repository.map(str::to_owned),
        reason: reason.to_owned(),
    }
    .envelope(&context)?;
    RunnerState::new(home).write::<_, StateError>(|tx| {
        save(
            tx,
            &Standing {
                project: project.clone(),
                verdict: Verdict::Checking,
                at: now,
                session: None,
                commit: None,
                needs: BTreeMap::new(),
            },
        )?;
        event_log::record_local_on(tx, &owed, now)?;
        Ok(())
    })?;
    crate::transport::announce(home, now);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_check_without_a_result_is_under_way_for_six_hours_and_then_owed_again() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let project = ProjectSlug::parse("demo").unwrap();
        let asked: Timestamp = "2030-01-01T10:00:00Z".parse().unwrap();
        request(&home, &project, None, "a todo came up", asked).unwrap();
        let known = |hours: i64| {
            let now = asked + SignedDuration::from_hours(hours);
            current(&home, &project, None, now).unwrap()
        };

        assert_eq!(known(5), Some(Verdict::Checking));
        assert_eq!(known(6), None);
    }
}
