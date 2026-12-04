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
use instrukt_core::state_db::rusqlite::params;
use jiff::Timestamp;
use ring::rand::{SecureRandom as _, SystemRandom};

use crate::event_log;
use crate::events::{EmissionContext, Event, EventHomeOwner, EventLogError};
use crate::interfaces::{TodoWorkspaceOwnership, WorkInterfaceError};
use crate::state::{self, RunnerState, StateError};

/// One active ad-hoc worktree submission recorded on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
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

/// Verifies Git and worktree-ownership facts for `cwd`, upserts
/// `worktree_submissions`, and appends `runner.worktree_submitted` atomically.
pub fn submit(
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
    let worktree_text = canonical
        .to_str()
        .ok_or_else(|| SubmissionError::NonUtf8Worktree {
            worktree: canonical.clone(),
        })?
        .to_owned();

    let listed = git::worktrees(&canonical)?;
    let primary_checkout = listed
        .first()
        .map(|primary| git::canonical_path(&primary.path))
        .ok_or_else(|| SubmissionError::PrunableWorktree {
            worktree: canonical.clone(),
        })?;

    let companies_dir = git::canonical_path(&home.companies_dir());
    if canonical.starts_with(&companies_dir) || primary_checkout.starts_with(&companies_dir) {
        return Err(SubmissionError::CompanyHome);
    }
    check_not_company_root(&primary_checkout)?;

    let project_record = PublishedRecord::load_all(home)?
        .into_iter()
        .find(|record| git::canonical_path(&record.checkout) == primary_checkout)
        .ok_or_else(|| SubmissionError::UnregisteredProject {
            worktree: canonical.clone(),
        })?;
    let (project, project_root) = (project_record.project, project_record.checkout);

    let (index, entry) = listed
        .into_iter()
        .enumerate()
        .find(|(_, entry)| git::canonical_path(&entry.path) == canonical)
        .ok_or_else(|| SubmissionError::PrunableWorktree {
            worktree: canonical.clone(),
        })?;
    if index == 0 {
        return Err(SubmissionError::PrimaryCheckout {
            worktree: canonical,
        });
    }
    if entry.prunable {
        return Err(SubmissionError::PrunableWorktree {
            worktree: canonical,
        });
    }
    if ownership.owns_worktree(&project, &canonical)? {
        return Err(SubmissionError::TodoOwnedWorktree {
            project,
            worktree: canonical,
        });
    }

    let branch = entry.branch.ok_or_else(|| SubmissionError::DetachedHead {
        worktree: canonical.clone(),
    })?;
    if branch == git::default_branch(&project_root, "origin")? {
        return Err(SubmissionError::CanonicalBranch { branch });
    }
    if !git::run(
        &canonical,
        ["status", "--porcelain", "--untracked-files=all"],
    )?
    .trim()
    .is_empty()
    {
        return Err(SubmissionError::DirtyWorktree {
            worktree: canonical,
        });
    }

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
    let submission_id = generate_submission_id()?;
    let source = instrukt_core::machine::machine_id(home)?.to_string();

    let submission = WorktreeSubmission {
        project: project.clone(),
        worktree: canonical,
        submission_id: submission_id.clone(),
        branch: branch.clone(),
        head: head.clone(),
        session: session.clone(),
        submitted_at: now,
    };
    let event = Event::WorktreeSubmitted {
        project,
        branch,
        head,
        worktree: worktree_text.clone(),
        session: session.clone(),
        submission_id: submission_id.clone(),
    };
    let context = EmissionContext {
        source,
        time: now,
        project_owner: EventHomeOwner::Unresolved,
        caller_session: session.as_ref().map(ToString::to_string),
    };

    RunnerState::new(home).write(|tx| -> Result<(), SubmissionError> {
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
                worktree_text,
                submission_id,
                submission.branch,
                submission.head.as_str(),
                submission.session.as_ref().map(ToString::to_string),
                submission.submitted_at.to_string(),
            ],
        )
        .map_err(state::sql(&path))?;
        event_log::append(tx, &event, &context)?;
        Ok(())
    })?;
    Ok(submission)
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

fn check_not_company_root(primary_checkout: &Path) -> Result<(), SubmissionError> {
    let path = primary_checkout.join(CONFIG_FILE_NAME);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => {
            return Err(SubmissionError::UnreadableProjectConfig {
                path,
                reason: err.to_string(),
            });
        }
    };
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
        RootDocument::Unreadable(reason) => {
            Err(SubmissionError::UnreadableProjectConfig { path, reason })
        }
    }
}

fn generate_submission_id() -> Result<String, SubmissionError> {
    let mut bytes = [0u8; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| SubmissionError::Random("system RNG unavailable".into()))?;
    Ok(hex::encode(bytes))
}
