//! Runner-owned durable aggregate for submitted ad-hoc linked worktrees
//! (`project/instrukt/spec/feature/runner/worktree-submission`).
//!
//! `submit` verifies only Git facts, registered ordinary-project ownership,
//! company-home exclusion, and todo-workspace exclusion, then atomically upserts
//! `worktree_submissions` and appends `runner.worktree_submitted` under
//! `state/writer.lock`. Performs zero review, exemption, CI, PR, or naming checks.

use std::path::{Path, PathBuf};

use instrukt_core::config::{self, CONFIG_FILE_NAME, Configuration, Env, RootDocument};
use instrukt_core::git;
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug, SessionRef};
use instrukt_core::publication::{self, PublishedRecord};
use instrukt_core::state_db::rusqlite::{Transaction, params};
use jiff::Timestamp;
use ring::rand::{SecureRandom as _, SystemRandom};

use crate::event_log;
use crate::events::{EmissionContext, Event, EventHomeOwner, EventLogError};
use crate::interfaces::{TodoWorkspaceOwnership, WorkInterfaceError};
use crate::state::{self, RunnerState, StateError};

/// One active ad-hoc worktree submission recorded on this computer.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WorktreeSubmission {
    pub project: ProjectSlug,
    pub worktree: PathBuf,
    pub submission_id: String,
    pub branch: String,
    pub head: CommitSha,
    pub session: Option<SessionRef>,
    pub submitted_at: Timestamp,
}

/// Refusal or failure while submitting an ad-hoc linked worktree.
#[derive(Debug, thiserror::Error)]
pub enum SubmissionError {
    #[error("not inside a git working tree at {}; run `instrukt repo submit` from a clean linked ad-hoc worktree", cwd.display())]
    NotInGitWorktree { cwd: PathBuf },
    #[error(
        "company homes submit knowledge proposals through pull-request review (`runner.proposal_approved`), not `instrukt repo submit` (`project/instrukt/spec/domain/company`)"
    )]
    CompanyHome,
    #[error("{} does not belong to a registered project on this computer; adopt and publish the project with `instrukt init` and `instrukt sync` first", worktree.display())]
    UnregisteredProject { worktree: PathBuf },
    #[error("cannot classify {}: {reason}", path.display())]
    UnreadableProjectConfig { path: PathBuf, reason: String },
    #[error("{} is the repository's primary checkout; ad-hoc work belongs in a linked worktree (`general/policy/commits`)", worktree.display())]
    PrimaryCheckout { worktree: PathBuf },
    #[error("{} is not an active linked worktree registered with git; repair or recreate the worktree before submitting", worktree.display())]
    PrunableWorktree { worktree: PathBuf },
    #[error("{} is a recorded todo worktree of `{project}`; hand off todo work through the todo lifecycle (`general/principle/trust-and-guardrails`), not `instrukt repo submit`", worktree.display())]
    TodoOwnedWorktree {
        project: ProjectSlug,
        worktree: PathBuf,
    },
    #[error("{} is on a detached HEAD; attach a non-canonical branch before running `instrukt repo submit` (`general/policy/commits`)", worktree.display())]
    DetachedHead { worktree: PathBuf },
    #[error(
        "branch `{branch}` is the repository's canonical default branch; submit work from a non-canonical branch (`general/policy/commits`)"
    )]
    CanonicalBranch { branch: String },
    #[error("{} has uncommitted changes; commit or clear staged, unstaged, and untracked changes before running `instrukt repo submit`", worktree.display())]
    DirtyWorktree { worktree: PathBuf },
    #[error("cannot resolve HEAD commit in {}: {detail}", worktree.display())]
    UnresolvableHead { worktree: PathBuf, detail: String },
    #[error("worktree path {} is not valid UTF-8", worktree.display())]
    NonUtf8Worktree { worktree: PathBuf },
    #[error("cannot generate submission identity: {0}")]
    Random(String),
    #[error(transparent)]
    Git(#[from] git::GitError),
    #[error(transparent)]
    Config(#[from] config::ConfigError),
    #[error(transparent)]
    Publication(#[from] publication::PublicationStateError),
    #[error(transparent)]
    Ownership(#[from] WorkInterfaceError),
    #[error(transparent)]
    State(#[from] StateError),
    #[error(transparent)]
    EventLog(#[from] EventLogError),
    #[error(transparent)]
    Machine(#[from] instrukt_core::machine::MachineError),
}

/// Verifies Git and worktree-ownership facts for `cwd` and names what a
/// submission of it hands in. Records nothing.
pub fn inspect(
    home: &Home,
    cwd: &Path,
    env: &Env,
    ownership: &dyn TodoWorkspaceOwnership,
    now: Timestamp,
) -> Result<WorktreeSubmission, SubmissionError> {
    let raw_root = git::worktree_root(cwd)?.ok_or_else(|| SubmissionError::NotInGitWorktree {
        cwd: cwd.to_path_buf(),
    })?;
    let canonical = git::canonical_path(&raw_root);
    path_text(&canonical)?;

    let listed = git::worktrees(&canonical)?;
    let primary_checkout = listed
        .first()
        .map(|primary| git::canonical_path(&primary.path))
        .ok_or_else(|| SubmissionError::PrunableWorktree {
            worktree: canonical.clone(),
        })?;

    let config_path = primary_checkout.join(CONFIG_FILE_NAME);
    check_company_home(&config_path, read_optional_config)?;

    let project_record = find_registered_project(
        &canonical,
        &primary_checkout,
        PublishedRecord::load_all(home)?,
    )?;
    let (project, project_root) = (project_record.project, project_record.checkout);

    let entry = select_linked_worktree(&canonical, listed)?;
    if ownership.owns_worktree(&project, &canonical)? {
        return Err(SubmissionError::TodoOwnedWorktree {
            project,
            worktree: canonical,
        });
    }

    let branch = validate_branch_and_status(
        &canonical,
        entry.branch,
        || Ok(git::default_branch(&project_root, "origin")?),
        || {
            Ok(git::run(
                &canonical,
                ["status", "--porcelain", "--untracked-files=all"],
            )?)
        },
    )?;

    let raw_head =
        git::run(&canonical, ["rev-parse", "--verify", "HEAD^{commit}"]).map_err(|err| {
            SubmissionError::UnresolvableHead {
                worktree: canonical.clone(),
                detail: err.to_string(),
            }
        })?;
    let head =
        CommitSha::parse(raw_head.trim()).map_err(|err| SubmissionError::UnresolvableHead {
            worktree: canonical.clone(),
            detail: err.to_string(),
        })?;

    let session = Configuration::load_global(home)?.caller(env)?;
    Ok(WorktreeSubmission {
        project,
        worktree: canonical,
        submission_id: generate_submission_id()?,
        branch,
        head,
        session,
        submitted_at: now,
    })
}

/// Records `submission` of a worktree here and appends
/// `runner.worktree_submitted`, both or neither.
pub fn record_submission(
    home: &Home,
    submission: &WorktreeSubmission,
) -> Result<(), SubmissionError> {
    let worktree = path_text(&submission.worktree)?;
    let (event, context) = announcement(home, submission, worktree.clone())?;
    RunnerState::new(home).write(|tx| -> Result<(), SubmissionError> {
        record(tx, submission, &worktree)?;
        event_log::append(tx, &event, &context)?;
        Ok(())
    })
}

/// Hands `submission`, whose worktree is on another computer, to integration
/// here. That computer releases the worktree, so no row of it is kept. A
/// repeat names the same submission and is announced once.
pub fn accept(home: &Home, submission: &WorktreeSubmission) -> Result<(), SubmissionError> {
    let worktree = path_text(&submission.worktree)?;
    let (event, context) = announcement(home, submission, worktree)?;
    RunnerState::new(home).write(|tx| -> Result<(), SubmissionError> {
        event_log::append(tx, &event, &context)?;
        Ok(())
    })
}

fn announcement(
    home: &Home,
    submission: &WorktreeSubmission,
    worktree: String,
) -> Result<(Event, EmissionContext), SubmissionError> {
    let event = Event::WorktreeSubmitted {
        project: submission.project.clone(),
        branch: submission.branch.clone(),
        head: submission.head.clone(),
        worktree,
        session: submission.session.clone(),
        submission_id: submission.submission_id.clone(),
    };
    let context = EmissionContext {
        source: instrukt_core::machine::machine_id(home)?.to_string(),
        time: submission.submitted_at,
        project_owner: EventHomeOwner::Unresolved,
        caller_session: submission.session.as_ref().map(ToString::to_string),
    };
    Ok((event, context))
}

fn path_text(worktree: &Path) -> Result<String, SubmissionError> {
    let text = worktree.to_str().map(str::to_owned);
    text.ok_or_else(|| SubmissionError::NonUtf8Worktree {
        worktree: worktree.to_path_buf(),
    })
}

/// Keeps the worktree of `submission` as one that waits here until its head is
/// on the canonical branch and is then released. Announces nothing, since the
/// computer that integrates it already knows.
pub fn await_merge(home: &Home, submission: &WorktreeSubmission) -> Result<(), SubmissionError> {
    let worktree = git::canonical_path(&submission.worktree);
    let text = path_text(&worktree)?;
    let waiting = WorktreeSubmission {
        worktree,
        ..submission.clone()
    };
    RunnerState::new(home).write(|tx| Ok(record(tx, &waiting, &text)?))
}

fn record(
    tx: &Transaction<'_>,
    submission: &WorktreeSubmission,
    worktree: &str,
) -> Result<(), StateError> {
    let path = state::db_path(tx);
    tx.execute(
        "INSERT INTO worktree_submissions
             (project, worktree, submission_id, branch, head, session, submitted_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(project, worktree) DO UPDATE SET
             submission_id = excluded.submission_id,
             branch = excluded.branch,
             head = excluded.head,
             session = excluded.session,
             submitted_at = excluded.submitted_at",
        params![
            submission.project.as_str(),
            worktree,
            submission.submission_id,
            submission.branch,
            submission.head.as_str(),
            submission.session.as_ref().map(ToString::to_string),
            submission.submitted_at.to_string(),
        ],
    )
    .map_err(state::sql(&path))?;
    Ok(())
}

/// Reads active ad-hoc worktree submissions for `project` lock-free and non-migrating.
pub fn list_active(
    home: &Home,
    project: &ProjectSlug,
) -> Result<Vec<WorktreeSubmission>, StateError> {
    let read = RunnerState::new(home).read(|conn, path| {
        let sql = state::sql(path);
        let mut stmt = conn
            .prepare(
                "SELECT project, worktree, submission_id, branch, head, session, submitted_at
                 FROM worktree_submissions WHERE project = ?1 ORDER BY worktree ASC",
            )
            .map_err(&sql)?;
        let rows = stmt
            .query_map(params![project.as_str()], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, String>(6)?,
                ))
            })
            .map_err(&sql)?;
        let mut out = Vec::new();
        for row in rows {
            let (proj, wt, submission_id, branch, head, session, submitted_at) =
                row.map_err(&sql)?;
            out.push(WorktreeSubmission {
                project: ProjectSlug::parse(&proj).map_err(|e| state::invalid(path, e))?,
                worktree: PathBuf::from(wt),
                submission_id,
                branch,
                head: CommitSha::parse(&head).map_err(|e| state::invalid(path, e))?,
                session: session
                    .map(|raw| SessionRef::parse(&raw))
                    .transpose()
                    .map_err(|e| state::invalid(path, e))?,
                submitted_at: submitted_at.parse().map_err(|e| state::invalid(path, e))?,
            });
        }
        Ok(out)
    })?;
    Ok(read.unwrap_or_default())
}

/// Conditionally retires a post-merge submission matching `(project, worktree, submission_id)`.
/// Called strictly under `ad-hoc-release` -> `writer` lock order.
pub fn retire(
    home: &Home,
    project: &ProjectSlug,
    worktree: &Path,
    submission_id: &str,
) -> Result<bool, StateError> {
    let worktree_text = worktree.to_string_lossy();
    RunnerState::new(home).write(|tx| {
        let path = state::db_path(tx);
        let deleted = tx
            .execute(
                "DELETE FROM worktree_submissions
                 WHERE project = ?1 AND worktree = ?2 AND submission_id = ?3",
                params![project.as_str(), worktree_text.as_ref(), submission_id],
            )
            .map_err(state::sql(&path))?;
        Ok(deleted > 0)
    })
}

fn read_optional_config(path: &Path) -> Result<Option<Vec<u8>>, SubmissionError> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(SubmissionError::UnreadableProjectConfig {
            path: path.to_path_buf(),
            reason: err.to_string(),
        }),
    }
}

fn check_company_home(
    config_path: &Path,
    read_config: impl FnOnce(&Path) -> Result<Option<Vec<u8>>, SubmissionError>,
) -> Result<(), SubmissionError> {
    let bytes = read_config(config_path)?;
    match config::classify_root(bytes.as_deref()) {
        RootDocument::Absent
        | RootDocument::ProjectLayer {
            company_repository: false,
            ..
        } => Ok(()),
        RootDocument::ProjectLayer {
            company_repository: true,
            ..
        } => Err(SubmissionError::CompanyHome),
        RootDocument::Unreadable(reason) => Err(SubmissionError::UnreadableProjectConfig {
            path: config_path.to_path_buf(),
            reason,
        }),
    }
}

fn find_registered_project(
    canonical: &Path,
    primary_checkout: &Path,
    records: Vec<PublishedRecord>,
) -> Result<PublishedRecord, SubmissionError> {
    records
        .into_iter()
        .find(|record| git::canonical_path(&record.checkout) == primary_checkout)
        .ok_or_else(|| SubmissionError::UnregisteredProject {
            worktree: canonical.to_path_buf(),
        })
}

fn select_linked_worktree(
    canonical: &Path,
    listed: Vec<git::Worktree>,
) -> Result<git::Worktree, SubmissionError> {
    let (index, entry) = listed
        .into_iter()
        .enumerate()
        .find(|(_, entry)| git::canonical_path(&entry.path) == canonical)
        .ok_or_else(|| SubmissionError::PrunableWorktree {
            worktree: canonical.to_path_buf(),
        })?;
    if index == 0 {
        return Err(SubmissionError::PrimaryCheckout {
            worktree: canonical.to_path_buf(),
        });
    }
    if entry.prunable {
        return Err(SubmissionError::PrunableWorktree {
            worktree: canonical.to_path_buf(),
        });
    }
    Ok(entry)
}

fn validate_branch_and_status(
    canonical: &Path,
    branch: Option<String>,
    default_branch: impl FnOnce() -> Result<String, SubmissionError>,
    porcelain_status: impl FnOnce() -> Result<String, SubmissionError>,
) -> Result<String, SubmissionError> {
    let branch = branch.ok_or_else(|| SubmissionError::DetachedHead {
        worktree: canonical.to_path_buf(),
    })?;
    if branch == default_branch()? {
        return Err(SubmissionError::CanonicalBranch { branch });
    }
    if !porcelain_status()?.trim().is_empty() {
        return Err(SubmissionError::DirtyWorktree {
            worktree: canonical.to_path_buf(),
        });
    }
    Ok(branch)
}

pub fn generate_submission_id() -> Result<String, SubmissionError> {
    let mut bytes = [0u8; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| SubmissionError::Random("system RNG unavailable".into()))?;
    Ok(hex::encode(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use instrukt_core::config::PROJECT_SCHEMA_VERSION;
    use instrukt_core::git::Worktree;

    fn wt(path: &str, branch: Option<&str>, prunable: bool) -> Worktree {
        Worktree {
            path: PathBuf::from(path),
            head: None,
            branch: branch.map(str::to_owned),
            locked: None,
            prunable,
        }
    }

    fn demo_record() -> Result<PublishedRecord, Box<dyn std::error::Error>> {
        Ok(PublishedRecord {
            project: ProjectSlug::parse("demo")?,
            commit: CommitSha::parse("0123456789abcdef0123456789abcdef01234567")?,
            checkout: PathBuf::from("/workspace/demo"),
            remote: None,
        })
    }

    fn sample_worktrees() -> Vec<Worktree> {
        vec![
            wt("/repo", Some("main"), false),
            wt("/wt/active", Some("fix/one"), false),
            wt("/wt/gone", Some("fix/gone"), true),
        ]
    }

    #[test]
    fn check_company_home_accepts_ordinary_project_under_companies_directory() {
        let project_yaml = format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: app\n");
        let result = check_company_home(
            Path::new("/home/instrukt/companies/acme/projects/app/instrukt.yaml"),
            |_| Ok(Some(project_yaml.into_bytes())),
        );
        assert!(result.is_ok());
    }

    #[test]
    fn check_company_home_rejects_company_repository_config() {
        let company_yaml = format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: company-acme\ncompany_repository: true\n"
        );
        let result = check_company_home(Path::new("/repo/instrukt.yaml"), |_| {
            Ok(Some(company_yaml.into_bytes()))
        });
        assert!(matches!(result, Err(SubmissionError::CompanyHome)));
    }

    #[test]
    fn check_company_home_accepts_ordinary_project_config() {
        let project_yaml = format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\n");
        let result = check_company_home(Path::new("/repo/instrukt.yaml"), |_| {
            Ok(Some(project_yaml.into_bytes()))
        });
        assert!(result.is_ok());
    }

    #[test]
    fn find_registered_project_returns_record_matching_primary_checkout()
    -> Result<(), Box<dyn std::error::Error>> {
        let found = find_registered_project(
            Path::new("/workspace/wt"),
            Path::new("/workspace/demo"),
            vec![demo_record()?],
        )?;
        assert_eq!(found.project.as_str(), "demo");
        Ok(())
    }

    #[test]
    fn find_registered_project_rejects_unregistered_primary_checkout()
    -> Result<(), Box<dyn std::error::Error>> {
        let result = find_registered_project(
            Path::new("/workspace/wt"),
            Path::new("/workspace/other"),
            vec![demo_record()?],
        );
        assert!(matches!(
            result,
            Err(SubmissionError::UnregisteredProject { .. })
        ));
        Ok(())
    }

    #[test]
    fn select_linked_worktree_rejects_primary_checkout() {
        let result = select_linked_worktree(Path::new("/repo"), sample_worktrees());
        assert!(matches!(
            result,
            Err(SubmissionError::PrimaryCheckout { .. })
        ));
    }

    #[test]
    fn select_linked_worktree_rejects_prunable_entry() {
        let result = select_linked_worktree(Path::new("/wt/gone"), sample_worktrees());
        assert!(matches!(
            result,
            Err(SubmissionError::PrunableWorktree { .. })
        ));
    }

    #[test]
    fn select_linked_worktree_rejects_missing_entry() {
        let result = select_linked_worktree(Path::new("/wt/missing"), sample_worktrees());
        assert!(matches!(
            result,
            Err(SubmissionError::PrunableWorktree { .. })
        ));
    }

    #[test]
    fn select_linked_worktree_accepts_active_linked_worktree() {
        let result = select_linked_worktree(Path::new("/wt/active"), sample_worktrees());
        assert!(matches!(
            result,
            Ok(selected) if selected.branch.as_deref() == Some("fix/one")
        ));
    }

    #[test]
    fn validate_branch_and_status_rejects_detached_head() {
        let result = validate_branch_and_status(
            Path::new("/wt/active"),
            None,
            || Ok("main".into()),
            || Ok(String::new()),
        );
        assert!(matches!(result, Err(SubmissionError::DetachedHead { .. })));
    }

    #[test]
    fn validate_branch_and_status_rejects_canonical_default_branch() {
        let result = validate_branch_and_status(
            Path::new("/wt/active"),
            Some("main".into()),
            || Ok("main".into()),
            || Ok(String::new()),
        );
        assert!(matches!(
            result,
            Err(SubmissionError::CanonicalBranch { .. })
        ));
    }

    #[test]
    fn validate_branch_and_status_rejects_dirty_worktree() {
        let result = validate_branch_and_status(
            Path::new("/wt/active"),
            Some("fix/one".into()),
            || Ok("main".into()),
            || Ok("?? dirty.txt\n".into()),
        );
        assert!(matches!(result, Err(SubmissionError::DirtyWorktree { .. })));
    }

    #[test]
    fn validate_branch_and_status_accepts_clean_feature_branch()
    -> Result<(), Box<dyn std::error::Error>> {
        let branch = validate_branch_and_status(
            Path::new("/wt/active"),
            Some("fix/one".into()),
            || Ok("main".into()),
            || Ok(String::new()),
        )?;
        assert_eq!(branch, "fix/one");
        Ok(())
    }
}
