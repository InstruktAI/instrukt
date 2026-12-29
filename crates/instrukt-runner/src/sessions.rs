//! Unattended runtime operations with durable, keyed start recovery.
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use instrukt_core::capabilities::{Action, Capabilities};
use instrukt_core::config::{Configuration, Env, RuntimeDeclaration};
use instrukt_core::home::Home;
use instrukt_core::ids::SessionRef;
use jiff::Timestamp;
use serde::Serialize;

pub use instrukt_runtime::{ExecutionRootCause, RUNTIME_COMMAND_TIMEOUT, SessionState};

use crate::keyed;
use crate::process::ProcessError;
use crate::runtime::{
    Capability, Presence, RuntimeAdapter, RuntimeError, RuntimeRegistry, RuntimeStart,
    WorktreeRequest,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Observation {
    State(SessionState),
    Unobservable(String),
}

#[derive(Debug, thiserror::Error)]
pub enum SessionsError {
    #[error("unknown compiled runtime adapter `{0}`")]
    UnknownRuntime(String),
    #[error("thread {0} is no longer available")]
    Gone(SessionRef),
    #[error("no selected runtime caller context is available")]
    NoActiveRuntime,
    #[error("runtime `{runtime}` lacks the {capability} capability")]
    MissingCapability {
        runtime: String,
        capability: Capability,
    },
    #[error("runtime `{runtime}` {operation} failed: {detail}")]
    Failed {
        runtime: String,
        operation: String,
        detail: String,
    },
    #[error(
        "runtime `{runtime}` {operation} returned an invalid response ({category} at {line}:{column})"
    )]
    InvalidResponse {
        runtime: String,
        operation: String,
        category: &'static str,
        line: usize,
        column: usize,
    },
    #[error("runtime key conflict for `{0}`; no thread was selected or started")]
    KeyConflict(String),
    #[error(
        "runtime key conflict for `{key}` among {}; archive or delete the extra thread",
        threads.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ")
    )]
    ConflictingThreads {
        key: String,
        threads: Vec<SessionRef>,
    },
    #[error(
        "thread {session} for `{key}` changed native project from `{retained}` to `{observed}`; restore its original project before delivering pending work"
    )]
    ProjectChanged {
        key: String,
        session: SessionRef,
        retained: String,
        observed: String,
    },
    #[error("recorded start inputs differ for `{0}`; retry with the original inputs")]
    ChangedRequest(String),
    #[error(
        "native project for {session} under `{key}` is unverified; restore its retained project evidence"
    )]
    ProjectUnverified { key: String, session: SessionRef },
    #[error("thread {0} is still being placed: the runtime is preparing its requested worktree")]
    PlacementPreparing(SessionRef),
    #[error(
        "no runtime project at {} can be used ({cause}); retried on later passes, or run `instrukt install`",
        checkout.display()
    )]
    ExecutionRootUnavailable {
        checkout: PathBuf,
        cause: ExecutionRootCause,
    },
    #[error(
        "thread {session} runs in a runtime project not rooted at {}{}",
        checkout.display(),
        if *idle { "; it rolls over to the checkout's own project" } else { "; it rolls over once idle or archived" }
    )]
    ThreadMisplaced {
        key: Option<String>,
        session: SessionRef,
        checkout: PathBuf,
        idle: bool,
    },
    #[error("{0}")]
    Refused(String),
    // Every ordinary list has a candidate. Only an explicit company
    // account order can leave the role without a single choice to try.
    #[error("{}", if tried.is_empty() {
        "no model candidate for this role matches the company's allowed profiles. Check the role in agents.yaml and the profiles in company.yaml".to_owned()
    } else {
        format!("no agent of the dispatch order could start (tried: {})", tried.join(", "))
    })]
    OrderExhausted { tried: Vec<String> },
    #[error(transparent)]
    Runtime(RuntimeError),
    #[error(transparent)]
    Config(#[from] instrukt_core::config::ConfigError),
    #[error(transparent)]
    State(#[from] crate::state::StateError),
    #[error(transparent)]
    Process(#[from] ProcessError),
}

impl From<RuntimeError> for SessionsError {
    fn from(error: RuntimeError) -> Self {
        match error {
            RuntimeError::UnknownRuntime(name) => Self::UnknownRuntime(name),
            RuntimeError::MissingCapability {
                runtime,
                capability,
            } => Self::MissingCapability {
                runtime,
                capability,
            },
            RuntimeError::Failed {
                runtime,
                operation,
                detail,
            } => Self::Failed {
                runtime,
                operation,
                detail,
            },
            RuntimeError::InvalidResponse {
                runtime,
                operation,
                category,
                line,
                column,
            } => Self::InvalidResponse {
                runtime,
                operation,
                category,
                line,
                column,
            },
            RuntimeError::PlacementPreparing(session) => Self::PlacementPreparing(session),
            RuntimeError::ProjectUnverified { key, session } => {
                Self::ProjectUnverified { key, session }
            }
            RuntimeError::ExecutionRootUnavailable { checkout, cause } => {
                Self::ExecutionRootUnavailable { checkout, cause }
            }
            RuntimeError::ThreadMisplaced {
                key,
                session,
                checkout,
                idle,
            } => Self::ThreadMisplaced {
                key,
                session,
                checkout,
                idle,
            },
            RuntimeError::Refused(msg) => Self::Refused(msg),
            RuntimeError::Process(err) => Self::Process(err),
            other => Self::Runtime(other),
        }
    }
}

impl SessionsError {
    pub fn is_gone(&self) -> bool {
        matches!(
            self,
            Self::Gone(_) | Self::Runtime(RuntimeError::ThreadNotFound { .. })
        )
    }

    pub fn start_certainly_failed(&self) -> bool {
        matches!(
            self,
            Self::UnknownRuntime(_)
                | Self::MissingCapability { .. }
                | Self::Config(_)
                | Self::ChangedRequest(_)
                | Self::Refused(_)
                | Self::OrderExhausted { .. }
        )
    }
}

#[derive(Clone)]
pub struct StartRequest<'a> {
    pub now: jiff::Timestamp,
    pub invocation: &'a keyed::RuntimeInvocation,
    pub message: &'a str,
    pub label: &'a str,
    pub worktree: Option<&'a str>,
    pub cwd: Option<&'a Path>,
    pub key: Option<&'a str>,
    pub base: Option<&'a str>,
    pub from: Option<&'a str>,
    /// The linked computer to start on, when it is not this one.
    pub elsewhere: Option<&'a Destination>,
}

/// Where a session starts on a linked computer, and what it runs on there:
/// accounts are that computer's, so it made that choice itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    pub place: crate::runtime::SessionPlace,
    pub selection: instrukt_core::config::AgentSelection,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Started {
    pub session: SessionRef,
    pub worktree: Option<PathBuf>,
    pub selection: Option<instrukt_core::config::AgentSelection>,
    pub key: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ListedSession {
    pub provider: Option<String>,
    pub model: Option<String>,
    pub session: SessionRef,
    pub title: Option<String>,
    pub state: String,
    pub settled: bool,
    pub semantic_key: Option<String>,
    pub last_activity: Option<jiff::Timestamp>,
    pub activity_source: Option<String>,
}

pub struct Sessions<'c> {
    home: &'c Home,
    config: &'c Configuration,
    env: &'c Env,
    runtimes: &'c RuntimeRegistry,
}

impl<'c> Sessions<'c> {
    pub fn new(
        home: &'c Home,
        config: &'c Configuration,
        env: &'c Env,
        runtimes: &'c RuntimeRegistry,
    ) -> Self {
        Self {
            home,
            config,
            env,
            runtimes,
        }
    }

    pub fn runner_runtime(&self) -> Result<&'static RuntimeDeclaration, SessionsError> {
        Ok(self.config.runner_runtime()?)
    }

    pub fn adapter(&self) -> Result<Arc<dyn RuntimeAdapter>, SessionsError> {
        let runtime = self.runner_runtime()?;
        Ok(self.runtimes.adapter(runtime.name(), self.env)?)
    }

    pub fn start(
        &self,
        role: &str,
        bindings: &dyn crate::interfaces::SessionBindings,
        request: &StartRequest<'_>,
    ) -> Result<Started, SessionsError> {
        let adapter = self.adapter()?;
        let (mut input, project) = self.input(request)?;
        if let Some(retained) = keyed::retained_request(self.home, adapter.as_ref(), &input.key)? {
            if retained.checkout != input.checkout {
                return Err(SessionsError::ChangedRequest(input.key.clone()));
            }
            input = retained;
        }
        if input.place.is_none() {
            input.candidates = Some(self.config.agents()?.select(Some(role), None)?);
        }
        let keyed::Launch { thread, selection } = keyed::start(
            adapter.as_ref(),
            &crate::runtime::RuntimeAssignment {
                bindings: Some(bindings),
                invocation: request.invocation,
                project: Some(project.as_str()),
                request: &input,
                existing_worktree: None,
                turn_files: &[],
                now: request.now,
            },
        )?;
        Ok(Started {
            session: thread.session,
            worktree: thread.worktree,
            selection,
            key: input.key,
        })
    }

    fn input(
        &self,
        request: &StartRequest<'_>,
    ) -> Result<(RuntimeStart, instrukt_core::ids::ProjectSlug), SessionsError> {
        let project = self.config.project()?.ok_or_else(|| {
            SessionsError::Refused("session starts need a registered project".into())
        })?;
        let checkout = self.config.project_root().or(request.cwd).ok_or_else(|| {
            SessionsError::Refused("session starts need a project checkout".into())
        })?;
        let checkout = instrukt_core::publication::PublishedRecord::load(self.home, &project)
            .map_err(|e| SessionsError::Refused(e.to_string()))?
            .map(|p| p.checkout)
            .map(Ok)
            .unwrap_or_else(|| instrukt_core::repository::primary_worktree(checkout))
            .map_err(|e| SessionsError::Refused(e.to_string()))?;
        if request.key.is_none()
            && let Some(key) = keyed::pending_run(self.home, project.as_str())?
        {
            return Err(SessionsError::Refused(format!(
                "recorded request `{key}` is still pending; retry its captured native launch"
            )));
        }
        let key = match request.key {
            Some(key) => key.to_owned(),
            None => format!(
                "instrukt:run:{}:{}",
                keyed::encode(project.as_str()),
                keyed::request_id()?
            ),
        };
        let worktree = request
            .worktree
            .map(|branch| {
                let valid =
                    instrukt_core::git::run(&checkout, ["check-ref-format", "--branch", branch])
                        .map_err(|e| SessionsError::Refused(e.to_string()))?;
                if valid != branch {
                    return Err(SessionsError::Refused(
                        "a worktree needs a literal new branch name".into(),
                    ));
                }
                if request.key.is_none()
                    && instrukt_core::git::succeeds(
                        &checkout,
                        [
                            "show-ref",
                            "--verify",
                            "--quiet",
                            &format!("refs/heads/{branch}"),
                        ],
                    )
                    .map_err(|e| SessionsError::Refused(e.to_string()))?
                {
                    return Err(SessionsError::Refused(format!(
                        "worktree branch `{branch}` already exists; no runtime request was started"
                    )));
                }
                let from = match request.from {
                    Some(base) => base.to_owned(),
                    None => instrukt_core::github::default_branch(&checkout)
                        .map_err(|e| SessionsError::Refused(e.to_string()))?,
                };
                let base = instrukt_core::git::run(
                    &checkout,
                    [
                        "rev-parse",
                        "--verify",
                        &format!("{}^{{commit}}", request.base.unwrap_or(&from)),
                    ],
                )
                .map_err(|e| SessionsError::Refused(e.to_string()))?;
                Ok::<_, SessionsError>(WorktreeRequest {
                    from,
                    base,
                    branch: branch.to_owned(),
                })
            })
            .transpose()?;
        let input = RuntimeStart {
            place: request.elsewhere.map(|there| there.place.clone()),
            selection: request.elsewhere.map(|there| there.selection.clone()),
            selection_evidence: None,
            checkout,
            title: request.label.to_owned(),
            key,
            brief: if crate::control::Control::is_control_only(request.message) {
                request.message.into()
            } else {
                crate::control::Control::Assignment.frame(request.message)
            },
            worktree,
            launch_modes: None,
            native_launch: None,
            candidates: None,
        };
        Ok((input, project))
    }

    pub fn followup(
        &self,
        role: &str,
        work: &dyn crate::interfaces::SessionBindings,
        session: &SessionRef,
        path: Option<&Path>,
        title: Option<&str>,
        request: &StartRequest<'_>,
    ) -> Result<Started, SessionsError> {
        if request.key.is_none() {
            return Err(SessionsError::Refused(
                "a follow-up needs its recorded start key".into(),
            ));
        }
        let (mut input, project) = self.input(request)?;

        let adapter = self.adapter()?;
        if let Some(retained) = keyed::retained_request(self.home, adapter.as_ref(), &input.key)? {
            input.place = retained.place;
        }
        let observed = adapter.read_state(session)?;
        if observed.presence() != Presence::Present
            || keyed::idle_misplaced(
                adapter.as_ref(),
                &input.checkout,
                &observed,
                Some(&input.key),
            )?
        {
            input.candidates = Some(self.config.agents()?.select(Some(role), None)?);
            let keyed::Launch { thread, selection } = keyed::succeed(
                adapter.as_ref(),
                &crate::runtime::FollowupAssignment {
                    bindings: Some(work),
                    original_request: None,
                    invocation: request.invocation,
                    request: &input,
                    session,
                    worktree_path: path,
                    project: Some(project.as_str()),
                    now: request.now,
                },
            )?;
            return Ok(Started {
                session: thread.session,
                worktree: thread.worktree,
                selection,
                key: input.key,
            });
        }
        if let Some(title) = title {
            input.title = title.to_owned();
        }
        let keyed::Launch { thread, selection } = keyed::followup(
            adapter.as_ref(),
            &crate::runtime::FollowupAssignment {
                bindings: Some(work),
                original_request: None,
                invocation: request.invocation,
                request: &input,
                session,
                worktree_path: path,
                project: Some(project.as_str()),
                now: request.now,
            },
        )?;
        Ok(Started {
            session: thread.session,
            worktree: thread.worktree,
            selection,
            key: input.key,
        })
    }

    pub fn send(
        &self,
        invocation: &keyed::RuntimeInvocation,
        work: Option<&dyn crate::interfaces::SessionBindings>,
        session: &SessionRef,
        entry: &crate::inputs::Entry<'_>,
    ) -> Result<crate::inputs::InputOutcome, SessionsError> {
        crate::inputs::enqueue(invocation, self.adapter()?.as_ref(), work, session, entry)
    }

    pub fn list(
        &self,
        cwd: &Path,
        since: Option<Duration>,
        now: jiff::Timestamp,
        caller: Option<&SessionRef>,
        capabilities: Option<&Capabilities>,
    ) -> Result<Vec<ListedSession>, SessionsError> {
        let project = self.config.project()?.ok_or_else(|| {
            SessionsError::Refused("session listing needs a registered project".into())
        })?;
        let checkout = instrukt_core::publication::PublishedRecord::load(self.home, &project)
            .map_err(|e| SessionsError::Refused(e.to_string()))?
            .map(|r| r.checkout)
            .map(Ok)
            .unwrap_or_else(|| {
                instrukt_core::repository::primary_worktree(
                    self.config.project_root().unwrap_or(cwd),
                )
            })
            .map_err(|e| SessionsError::Refused(e.to_string()))?;
        let cutoff = since
            .map(|since| {
                let age = jiff::SignedDuration::try_from(since)
                    .map_err(|e| SessionsError::Refused(e.to_string()))?;
                now.checked_sub(age)
                    .map_err(|e| SessionsError::Refused(e.to_string()))
            })
            .transpose()?;
        let mut listed = Vec::new();
        for thread in self.adapter()?.list(&checkout)? {
            if thread.state() == SessionState::Gone {
                continue;
            }
            let last_activity = thread.activity.as_ref().map(|a| a.at);
            if thread.settled
                && cutoff
                    .zip(last_activity)
                    .is_some_and(|(cutoff, activity)| activity < cutoff)
            {
                continue;
            }
            let state = if thread.settled && thread.state() == SessionState::InputReady {
                "settled".into()
            } else {
                thread.state().as_str().into()
            };
            let semantic_key = crate::state::RunnerState::new(self.home)
                .read(|conn, path| {
                    use instrukt_core::state_db::rusqlite::OptionalExtension;
                    conn.query_row(
                        "SELECT semantic_key FROM runtime_bindings WHERE runtime=?1 AND session=?2",
                        instrukt_core::state_db::rusqlite::params![
                            thread.session.runtime.as_str(),
                            thread.session.to_string()
                        ],
                        |row| row.get::<_, String>(0),
                    )
                    .optional()
                    .map_err(crate::state::sql(path))
                })?
                .flatten();
            listed.push(ListedSession {
                provider: thread.provider,
                model: thread.model,
                session: thread.session,
                title: thread.title,
                semantic_key,
                activity_source: thread
                    .activity
                    .map(|a| format!("{}: {}", a.source, a.meaning)),
                state,
                settled: thread.settled,
                last_activity,
            });
        }
        if capabilities.is_some_and(|caps| !caps.admits(Action::SessionObserve, false)) {
            listed.retain(|thread| Some(&thread.session) == caller);
        }
        listed.sort_by(|a, b| {
            b.last_activity
                .cmp(&a.last_activity)
                .then(a.session.to_string().cmp(&b.session.to_string()))
        });
        Ok(listed)
    }

    pub fn alive(
        &self,
        session: &SessionRef,
        now: Timestamp,
    ) -> Result<Observation, SessionsError> {
        Ok(self.observe(session, now)?.0)
    }

    /// The session's state, and whether its last run ended on a quota and is
    /// still to go on: the change that has it go on waits, or that quota is
    /// out and the session runs on nothing else yet.
    pub(crate) fn observe(
        &self,
        session: &SessionRef,
        now: Timestamp,
    ) -> Result<(Observation, bool), SessionsError> {
        // Read before the state: once the change is applied, the run goes on.
        let waits = crate::reselection::waits(&crate::state::RunnerState::new(self.home), session)?;
        Ok(match self.adapter()?.read_state(session) {
            Ok(thread) => {
                let ended = matches!(
                    thread.state(),
                    SessionState::InputReady | SessionState::EndedFailed
                )
                .then(|| self.record_capacity(session, now))
                .flatten();
                let goes_on = ended.is_some_and(|ended| {
                    waits
                        || (ended.until > now
                            && thread.provider.as_deref() == Some(ended.instance.as_str())
                            && thread.model.as_deref() == Some(ended.model.as_str()))
                });
                (Observation::State(thread.state()), goes_on)
            }
            Err(RuntimeError::ThreadNotFound { .. }) => {
                (Observation::State(SessionState::Gone), false)
            }
            Err(e) => (Observation::Unobservable(e.to_string()), false),
        })
    }

    /// Best-effort capacity observation never prevents recording the execution's state.
    pub fn record_capacity(
        &self,
        session: &SessionRef,
        now: Timestamp,
    ) -> Option<crate::agents::Exhausted> {
        self.adapter()
            .and_then(|adapter| {
                crate::agents::observe_capacity(self.home, adapter.as_ref(), session, now)
            })
            .unwrap_or_else(|error| {
                tracing::warn!(event="execution_capacity_unobserved", %session, %error);
                None
            })
    }
    pub fn model(&self, session: &SessionRef) -> Option<(String, String)> {
        let adapter = match self.adapter() {
            Ok(adapter) => adapter,
            Err(error) => {
                tracing::warn!(event = "session_model_unknown", session = %session, error = %error);
                return None;
            }
        };
        match adapter.read_state(session) {
            Ok(thread) => thread.provider.zip(thread.model),
            Err(error) => {
                tracing::warn!(event = "session_model_unknown", session = %session, error = %error);
                None
            }
        }
    }

    pub fn caller(&self) -> Result<SessionRef, SessionsError> {
        self.adapter()?
            .caller_identity(self.env)
            .map(|caller| caller.session)
            .ok_or(SessionsError::NoActiveRuntime)
    }
}
