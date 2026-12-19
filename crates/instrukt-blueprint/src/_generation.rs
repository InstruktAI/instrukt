//! Generation per remote-main revision
//! (`docs/project/spec/feature/blueprint/graph-generation.md`): a hook run
//! hands a revision over and returns at once; a detached worker maps it.
//!
//! # Mechanism
//!
//! Beside the graphs in the project's store
//! (`~/.instrukt/state/blueprint/<project>/`):
//!
//! ```text
//! queue.json         the queued revision; atomically overwritten by newer handoffs
//! generation.json    the last generation: its SHA, start and outcome
//! .generation.lock   held exclusively by the worker generating; one per project
//! .waiter.lock       held by the one worker waiting to generate
//! .checkout-*/       a running generation's checkout of its revision
//! ```
//!
//! [`Generation::start_generation`] atomically writes the queued revision and
//! starts a detached worker (`instrukt blueprint worker <project>`).
//!
//! **One generation at a time.** A worker first takes `.waiter.lock`
//! non-blockingly; if another worker already waits, that one will take the
//! queued revision and this one leaves. The waiter then blocks on
//! `.generation.lock`, drops `.waiter.lock`, closes any stale `running` record
//! as interrupted, and generates queued revisions one at a time until the queue
//! is empty. After releasing `.generation.lock` it checks the queue once more
//! so a revision queued during release is never left behind.
//!
//! **Status.** Workers take `.generation.lock` exclusively; `last_generation`
//! probes it shared first and reads `generation.json` second, so a completed
//! run is never read as interrupted. A `running` record while the lock is held
//! is running; once the lock is free, it is interrupted.
//!
//! A generation checks the revision's committed tree out into a private
//! directory with git plumbing (never the working tree, no hooks), runs the
//! engine there through `instrukt_core::process`, validates its output and
//! publishes it through [`GraphStore::publish`] — so a failed, refused or
//! interrupted run never replaces the latest graph.

use std::io;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use instrukt_core::config::{ConfigError, Configuration};
use instrukt_core::fsx::{self, FsError, LockGuard, SharedLockGuard};
use instrukt_core::git;
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_core::interfaces::{GenerationRequest, GraphGeneration, InterfaceError, MainAdvance};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::_engine::{Engine, EngineError};
use crate::_store::{GraphStore, StoreError};

/// The arguments, after the executable, that start the detached worker;
/// the project slug follows. The CLI routes them to [`run_worker`].
pub const WORKER_COMMAND: [&str; 2] = ["blueprint", "worker"];

const QUEUE_FILE: &str = "queue.json";
const QUEUE_TAKING_FILE: &str = ".queue.taking";
const STATUS_FILE: &str = "generation.json";
const GENERATION_LOCK_FILE: &str = ".generation.lock";
const WAITER_LOCK_FILE: &str = ".waiter.lock";
const CHECKOUT_PREFIX: &str = ".checkout-";

/// How long one engine run may take before it is ended.
pub(crate) const ENGINE_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// Generation could not record, start or complete a revision.
#[derive(Debug, thiserror::Error)]
pub enum GenerationError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Fs(#[from] FsError),
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Engine(#[from] EngineError),
    #[error("cannot read {path}: {source}")]
    Read { path: PathBuf, source: io::Error },
    #[error("{path} is not a valid generation record: {source}")]
    Record {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error("cannot check out {sha}: {source}")]
    Checkout {
        sha: CommitSha,
        source: instrukt_core::git::GitError,
    },
    #[error("cannot start the generation worker {program}: {source}")]
    Spawn { program: PathBuf, source: io::Error },
}

/// The last generation's outcome, as `blueprint status` shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenerationState {
    /// A worker is generating it.
    Running,
    /// It started and its worker ended before recording an outcome.
    Interrupted,
    /// Its graph is the latest graph.
    Mapped,
    /// It failed or its output was refused; the latest graph stayed.
    Failed { error: String },
}

/// The last generation of a project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastGeneration {
    pub sha: CommitSha,
    pub state: GenerationState,
}

impl LastGeneration {
    /// Whether it ended without making its revision the latest graph.
    pub fn is_failure(&self) -> bool {
        matches!(
            self.state,
            GenerationState::Interrupted | GenerationState::Failed { .. }
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Advance {
    Push,
    Pull,
}

/// A revision waiting for generation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Queued {
    sha: CommitSha,
    project_root: PathBuf,
    advance: Advance,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum Outcome {
    Running,
    Mapped {
        finished_at_ms: u64,
    },
    Failed {
        finished_at_ms: u64,
        error: String,
    },
    /// Its worker ended before recording a final outcome.
    Interrupted {
        finished_at_ms: u64,
    },
}

/// What `generation.json` holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Record {
    sha: CommitSha,
    started_at_ms: u64,
    outcome: Outcome,
}

/// Graph generation for repository's hook runs: records the revision and
/// starts the detached worker that maps it.
#[derive(Debug, Clone)]
pub struct Generation {
    home: Home,
    exe: PathBuf,
}

impl Generation {
    /// `exe` is the instrukt executable the worker runs as.
    pub fn new(home: Home, exe: PathBuf) -> Self {
        Self { home, exe }
    }

    fn start(&self, request: &GenerationRequest) -> Result<(), GenerationError> {
        let files = Files::new(&self.home, &request.project);
        files.enqueue(&Queued {
            sha: request.sha.clone(),
            project_root: request.project_root.clone(),
            advance: match request.advance {
                MainAdvance::Push => Advance::Push,
                MainAdvance::Pull => Advance::Pull,
            },
        })?;
        let mut command = Command::new(&self.exe);
        git::strip_repository_env(&mut command)
            .args(WORKER_COMMAND)
            .arg(request.project.as_str())
            .current_dir(&request.project_root)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            // Its own process group: a terminal's signals to git's group
            // do not reach it.
            .process_group(0);
        #[allow(
            clippy::zombie_processes,
            reason = "detached by design: the hook run returns at once and the worker is reparented when it exits"
        )]
        command.spawn().map_err(|source| GenerationError::Spawn {
            program: self.exe.clone(),
            source,
        })?;
        // Debug: a hook run's stderr is the developer's git output.
        tracing::debug!(
            event = "blueprint_generation_queued",
            project = %request.project,
            sha = %request.sha,
            advance = ?request.advance,
        );
        Ok(())
    }
}

impl GraphGeneration for Generation {
    fn start_generation(&self, request: &GenerationRequest) -> Result<(), InterfaceError> {
        self.start(request).map_err(|err| InterfaceError {
            module: "blueprint",
            message: err.to_string(),
        })
    }
}

/// The detached worker: generates the project's queued revisions one at a
/// time once nothing of an earlier generation runs; leaves at once when
/// another worker already waits. `now` is the invocation's clock.
pub fn run_worker(
    home: &Home,
    project: &ProjectSlug,
    now: &dyn Fn() -> Timestamp,
) -> Result<(), GenerationError> {
    let files = Files::new(home, project);
    loop {
        let Some(waiting) = LockGuard::try_acquire(&files.dir.join(WAITER_LOCK_FILE))? else {
            tracing::debug!(
                event = "blueprint_worker_yielded",
                project = %project,
                "another worker waits; it takes the queued revision"
            );
            return Ok(());
        };
        let held = LockGuard::wait(&files.dir.join(GENERATION_LOCK_FILE))?;
        drop(waiting);
        files.close_interrupted(now)?;
        while let Some(queued) = files.take()? {
            generate(home, project, &files, &queued, now)?;
        }
        drop(held);
        if files.queued()?.is_none() {
            return Ok(());
        }
    }
}

/// The project's last generation; `None` before the first.
pub fn last_generation(
    home: &Home,
    project: &ProjectSlug,
) -> Result<Option<LastGeneration>, GenerationError> {
    let files = Files::new(home, project);
    // No store yet: nothing has run (and taking the lock must not create it).
    match std::fs::metadata(&files.dir) {
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(GenerationError::Read {
                path: files.dir.clone(),
                source,
            });
        }
    }
    // The lock first, the record second: see "Status" above.
    let free = SharedLockGuard::try_acquire(&files.dir.join(GENERATION_LOCK_FILE))?;
    let Some(record) = files.read::<Record>(&files.status())? else {
        return Ok(None);
    };
    let state = state_of(&record, free.is_some());
    drop(free);
    Ok(Some(LastGeneration {
        sha: record.sha,
        state,
    }))
}

/// What a record says about its generation, given whether the generation
/// lock was free when it was read.
fn state_of(record: &Record, lock_free: bool) -> GenerationState {
    match &record.outcome {
        Outcome::Mapped { .. } => GenerationState::Mapped,
        Outcome::Failed { error, .. } => GenerationState::Failed {
            error: error.clone(),
        },
        Outcome::Interrupted { .. } => GenerationState::Interrupted,
        Outcome::Running if !lock_free => GenerationState::Running,
        Outcome::Running => GenerationState::Interrupted,
    }
}

/// Generates one revision and records its outcome. Only a failure to
/// record is an error; a failed generation is an outcome.
fn generate(
    home: &Home,
    project: &ProjectSlug,
    files: &Files,
    queued: &Queued,
    now: &dyn Fn() -> Timestamp,
) -> Result<(), GenerationError> {
    let now_ms = || millis(now());
    let started_at_ms = now_ms();
    files.record(&Record {
        sha: queued.sha.clone(),
        started_at_ms,
        outcome: Outcome::Running,
    })?;
    let outcome = match map(home, project, files, queued) {
        Ok(()) => {
            tracing::info!(
                event = "blueprint_generation_mapped",
                project = %project,
                sha = %queued.sha,
                duration_ms = now_ms().saturating_sub(started_at_ms),
            );
            Outcome::Mapped {
                finished_at_ms: now_ms(),
            }
        }
        Err(err) => {
            tracing::warn!(
                event = "blueprint_generation_failed",
                project = %project,
                sha = %queued.sha,
                error = %err,
            );
            Outcome::Failed {
                finished_at_ms: now_ms(),
                error: err.to_string(),
            }
        }
    };
    files
        .record(&Record {
            sha: queued.sha.clone(),
            started_at_ms,
            outcome,
        })
        .inspect_err(|err| {
            tracing::error!(
                event = "blueprint_generation_unrecorded",
                project = %project,
                sha = %queued.sha,
                error = %err,
                "the generation's outcome cannot be recorded"
            );
        })
}

/// Makes the revision's complete graph the latest graph: the stored one,
/// or one the engine produces from its committed tree.
fn map(
    home: &Home,
    project: &ProjectSlug,
    files: &Files,
    queued: &Queued,
) -> Result<(), GenerationError> {
    let store = GraphStore::new(home, project);
    let graph = match store.graph(&queued.sha)? {
        Some(graph) => graph,
        None => {
            let engine = Engine::from_setting(
                home,
                Configuration::load(home, Some(&queued.project_root))?.blueprint_engine()?,
            )?;
            instrukt_core::fsx::create_dir_all(&files.dir).map_err(|source| {
                GenerationError::Read {
                    path: files.dir.clone(),
                    source,
                }
            })?;
            let scratch = instrukt_core::fsx::temp_dir_in(
                tempfile::Builder::new().prefix(CHECKOUT_PREFIX),
                &files.dir,
            )
            .map_err(|source| GenerationError::Read {
                path: files.dir.clone(),
                source,
            })?;
            let tree = scratch.path().join("tree");
            instrukt_core::git::check_out_tree(
                &queued.project_root,
                queued.sha.as_str(),
                &scratch.path().join("index"),
                &tree,
            )
            .map_err(|source| GenerationError::Checkout {
                sha: queued.sha.clone(),
                source,
            })?;
            engine.generate(&tree, scratch.path(), ENGINE_TIMEOUT)?
        }
    };
    let published = store.publish(&queued.sha, &graph)?;
    for failure in &published.cleanup_failures {
        tracing::warn!(
            event = "blueprint_generation_cleanup_failed",
            path = %failure.path.display(),
            error = %failure.error,
        );
    }
    Ok(())
}

/// The generation files of one project's store.
struct Files {
    dir: PathBuf,
}

impl Files {
    fn new(home: &Home, project: &ProjectSlug) -> Self {
        Self {
            dir: GraphStore::new(home, project).dir().to_path_buf(),
        }
    }

    fn queue(&self) -> PathBuf {
        self.dir.join(QUEUE_FILE)
    }

    fn queue_taking(&self) -> PathBuf {
        self.dir.join(QUEUE_TAKING_FILE)
    }

    fn status(&self) -> PathBuf {
        self.dir.join(STATUS_FILE)
    }

    /// Closes a record left `running` by an interrupted worker before this
    /// worker starts generating.
    fn close_interrupted(&self, now: &dyn Fn() -> Timestamp) -> Result<(), GenerationError> {
        if let Some(record) = self.read::<Record>(&self.status())?
            && record.outcome == Outcome::Running
        {
            self.record(&Record {
                outcome: Outcome::Interrupted {
                    finished_at_ms: millis(now()),
                },
                ..record
            })?;
        }
        Ok(())
    }

    /// Atomically replaces the queued revision; a newer handoff supersedes an
    /// older one without a separate queue lock.
    fn enqueue(&self, queued: &Queued) -> Result<(), GenerationError> {
        self.write(&self.queue(), queued)
    }

    /// The queued revision, without taking it.
    fn queued(&self) -> Result<Option<Queued>, GenerationError> {
        self.read(&self.queue())
    }

    /// Atomically claims the queued revision off the queue (called only while
    /// holding `.generation.lock`). Moving `queue.json` to `.queue.taking`
    /// ensures a concurrent atomic overwrite of `queue.json` is never lost.
    fn take(&self) -> Result<Option<Queued>, GenerationError> {
        let taking = self.queue_taking();
        match fsx::rename(self.queue(), &taking) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                // Recover an unconsumed `.queue.taking` only if a prior worker
                // died between rename and removal.
                if !taking.exists() {
                    return Ok(None);
                }
            }
            Err(source) => {
                return Err(GenerationError::Read {
                    path: self.queue(),
                    source,
                });
            }
        }
        let queued = self.read::<Queued>(&taking)?;
        match fsx::remove_file(&taking) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(GenerationError::Read {
                    path: taking,
                    source,
                });
            }
        }
        Ok(queued)
    }

    fn record(&self, record: &Record) -> Result<(), GenerationError> {
        self.write(&self.status(), record)
    }

    fn write<T: Serialize>(&self, path: &Path, value: &T) -> Result<(), GenerationError> {
        let bytes = serde_json::to_vec_pretty(value).map_err(|source| GenerationError::Record {
            path: path.to_path_buf(),
            source,
        })?;
        Ok(fsx::atomic_write(path, &bytes)?)
    }

    fn read<T: for<'de> Deserialize<'de>>(
        &self,
        path: &Path,
    ) -> Result<Option<T>, GenerationError> {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(source) => {
                return Err(GenerationError::Read {
                    path: path.to_path_buf(),
                    source,
                });
            }
        };
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|source| GenerationError::Record {
                path: path.to_path_buf(),
                source,
            })
    }
}

fn millis(at: Timestamp) -> u64 {
    u64::try_from(at.as_millisecond()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_closed_by_the_next_worker_reads_as_interrupted_whoever_holds_the_lock() {
        let record: Record = serde_json::from_str(
            r#"{"sha": "0123456789abcdef0123456789abcdef01234567", "started_at_ms": 1,
                "outcome": {"state": "interrupted", "finished_at_ms": 2}}"#,
        )
        .unwrap();
        assert_eq!(state_of(&record, false), GenerationState::Interrupted);
    }

    #[test]
    fn a_running_record_reads_running_while_locked_and_interrupted_once_free() {
        let record: Record = serde_json::from_str(
            r#"{"sha": "0123456789abcdef0123456789abcdef01234567", "started_at_ms": 1,
                "outcome": {"state": "running"}}"#,
        )
        .unwrap();
        assert_eq!(state_of(&record, false), GenerationState::Running);
        assert_eq!(state_of(&record, true), GenerationState::Interrupted);
    }
}
