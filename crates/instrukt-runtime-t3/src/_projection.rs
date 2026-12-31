//! Live decoding of pinned T3 `orchestration.getThreadProjection` and
//! `orchestration.getThreadFamily` (`OrchestrationV2ThreadShell`) responses.
//! Zero live operational paths open T3's `statev2.sqlite`.
use std::path::PathBuf;

use instrukt_core::ids::{InputId, RunId, SessionRef};
use instrukt_runtime::{
    ActiveTurn, InputObservation, InputState, NativeActivity, ObservedTurn, OpeningInput,
    OpeningText, Presence, RuntimeError, SendEvidence, SessionState, Thread, TurnState, TypedInput,
};
use jiff::Timestamp;
use serde::Deserialize;
use serde_json::Value;

use crate::_t3_conversations::typed_by_owner;

/// A thread's status as T3 spells it in `t3 thread show`, `t3 thread list`, and family shells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ThreadStatus {
    Running,
    Preparing,
    Starting,
    Resuming,
    Queued,
    Waiting,
    WaitingForInput,
    WaitingForApproval,
    Idle,
    Completed,
    Stopped,
    Failed,
    Interrupted,
    Cancelled,
    RolledBack,
}

impl ThreadStatus {
    pub(crate) fn parse(native: &str) -> Option<Self> {
        use serde::de::IntoDeserializer as _;
        let spelling: serde::de::value::StrDeserializer<'_, serde::de::value::Error> =
            native.into_deserializer();
        Self::deserialize(spelling).ok()
    }

    pub(crate) fn state(self) -> SessionState {
        match self {
            Self::Running | Self::Preparing | Self::Starting | Self::Resuming | Self::Queued => {
                SessionState::Running
            }
            Self::Waiting => SessionState::Waiting,
            Self::WaitingForInput | Self::WaitingForApproval => SessionState::NeedsInput,
            Self::Idle | Self::Completed | Self::Stopped => SessionState::InputReady,
            Self::Failed | Self::Interrupted | Self::Cancelled | Self::RolledBack => {
                SessionState::EndedFailed
            }
        }
    }
}

/// Authoritative live operational signals from an `OrchestrationV2ThreadShell`
/// row returned by `orchestration.getThreadFamily`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LiveShell {
    pub(crate) status_raw: String,
    pub(crate) status: ThreadStatus,
    pub(crate) activity_run_status: Option<String>,
    pub(crate) has_pending_runtime_request: bool,
    pub(crate) has_pending_background_tasks: bool,
    pub(crate) blocked_on_thread_wait: bool,
}

impl LiveShell {
    /// Translates T3's live shell signals into neutral operational state and
    /// native status spelling.
    pub(crate) fn operational_state(
        &self,
        projection_pending_requests: u64,
    ) -> (SessionState, String) {
        if self.status.state() == SessionState::NeedsInput
            || self.has_pending_runtime_request
            || projection_pending_requests > 0
        {
            (SessionState::NeedsInput, self.status_raw.clone())
        } else if self.status.state() == SessionState::Running {
            (SessionState::Running, self.status_raw.clone())
        } else if let Some(ref run_status) = self.activity_run_status {
            (SessionState::Running, run_status.clone())
        } else if self.status.state() == SessionState::Waiting {
            (SessionState::Waiting, self.status_raw.clone())
        } else if self.status.state() == SessionState::InputReady
            && (self.has_pending_background_tasks || self.blocked_on_thread_wait)
        {
            (SessionState::Waiting, "waiting".to_owned())
        } else {
            (self.status.state(), self.status_raw.clone())
        }
    }

    /// Human-readable reason when any live shell signal indicates ongoing work.
    pub(crate) fn activity_reason(&self) -> Option<String> {
        if matches!(
            self.status.state(),
            SessionState::Running | SessionState::NeedsInput
        ) {
            Some(format!("thread status `{}`", self.status_raw))
        } else if let Some(ref run_status) = self.activity_run_status {
            Some(format!("activityRunStatus `{run_status}`"))
        } else if self.has_pending_runtime_request {
            Some("pending runtime request".into())
        } else if self.has_pending_background_tasks {
            Some("pending background tasks".into())
        } else if self.blocked_on_thread_wait {
            Some("blocked on thread wait".into())
        } else {
            None
        }
    }
}

pub(crate) fn opt_timestamp_present(shell: &Value, field: &str) -> Result<bool, RuntimeError> {
    match shell.get(field) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::String(s)) => Ok(!s.is_empty()),
        Some(_) => Err(obs(format!(
            "malformed `{field}` in T3 thread family shell"
        ))),
    }
}

pub(crate) fn opt_bg_tasks(value: Option<&Value>, surface: &str) -> Result<bool, RuntimeError> {
    match value {
        None => Ok(false),
        Some(Value::Array(items)) => Ok(!items.is_empty()),
        Some(_) => Err(obs(format!(
            "malformed `pendingBackgroundTasks` in T3 {surface}"
        ))),
    }
}

pub(crate) fn opt_blocked_wait(value: Option<&Value>, surface: &str) -> Result<bool, RuntimeError> {
    match value {
        None => Ok(false),
        Some(Value::Bool(blocked)) => Ok(*blocked),
        Some(_) => Err(obs(format!(
            "malformed `blockedOnThreadWait` in T3 {surface}"
        ))),
    }
}

/// Strictly parses live activity and status fields from an `OrchestrationV2ThreadShell`.
pub(crate) fn parse_live_shell(shell: &Value) -> Result<LiveShell, RuntimeError> {
    let raw_status = shell
        .get("status")
        .and_then(Value::as_str)
        .ok_or_else(|| obs("missing or non-string `status` in T3 thread family shell"))?;
    let status = ThreadStatus::parse(raw_status).ok_or_else(|| {
        obs(format!(
            "unrecognized T3 thread family shell status `{raw_status}`"
        ))
    })?;
    let activity_run_status = match shell.get("activityRunStatus") {
        None | Some(Value::Null) => None,
        Some(Value::String(s))
            if matches!(s.as_str(), "preparing" | "starting" | "running" | "waiting") =>
        {
            Some(s.clone())
        }
        Some(other) => {
            return Err(obs(format!("unrecognized `activityRunStatus`: {other}")));
        }
    };
    let has_pending_runtime_request = match shell.get("pendingRuntimeRequest") {
        None | Some(Value::Null) => false,
        Some(Value::Object(_)) => true,
        Some(_) => {
            return Err(obs(
                "malformed `pendingRuntimeRequest` in T3 thread family shell",
            ));
        }
    };
    let has_pending_background_tasks =
        opt_bg_tasks(shell.get("pendingBackgroundTasks"), "thread family shell")?;
    let blocked_on_thread_wait =
        opt_blocked_wait(shell.get("blockedOnThreadWait"), "thread family shell")?;
    Ok(LiveShell {
        status_raw: raw_status.to_owned(),
        status,
        activity_run_status,
        has_pending_runtime_request,
        has_pending_background_tasks,
        blocked_on_thread_wait,
    })
}

fn find_family_shell<'a>(
    family: &'a Value,
    thread_id: &str,
) -> Result<Option<&'a Value>, RuntimeError> {
    let threads = family
        .get("threads")
        .and_then(Value::as_array)
        .ok_or_else(|| obs("T3 thread family response is missing `threads` array"))?;
    let mut found = None;
    for shell in threads {
        if !shell.is_object() {
            return Err(obs("T3 thread family row is not a JSON object"));
        }
        let id = shell
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| obs("T3 thread family row is missing non-empty `id`"))?;
        if id == thread_id {
            found = Some(shell);
        }
    }
    Ok(found)
}

/// Native run lifecycle, distinct from the thread's coarse status vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RunStatus {
    Preparing,
    Queued,
    Starting,
    Running,
    Waiting,
    Completed,
    Failed,
    Interrupted,
    Cancelled,
    RolledBack,
}

impl RunStatus {
    fn is_active(self) -> bool {
        matches!(self, Self::Starting | Self::Running | Self::Waiting)
    }

    fn is_prestart(self) -> bool {
        matches!(self, Self::Preparing | Self::Queued)
    }

    fn is_unended(self) -> bool {
        self.is_prestart() || self.is_active()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectionEnvelope {
    thread: ProjectionThread,
    #[serde(default)]
    runs: Vec<ProjectionRun>,
    #[serde(default)]
    messages: Vec<ProjectionMessage>,
    #[serde(default)]
    runtime_requests: Vec<ProjectionRuntimeRequest>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectionModelSelection {
    instance_id: Option<String>,
    model: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectionThread {
    id: Option<String>,
    thread_id: Option<String>,
    project_id: Option<String>,
    title: Option<String>,
    branch: Option<String>,
    worktree_path: Option<PathBuf>,
    archived_at: Option<String>,
    deleted_at: Option<String>,
    archived: Option<bool>,
    model_selection: Option<ProjectionModelSelection>,
    provider_instance_id: Option<String>,
    model: Option<String>,
    settled_override: Option<String>,
    settled: Option<bool>,
    settled_at: Option<String>,
    active_run_id: Option<String>,
    latest_run_id: Option<String>,
    updated_at: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectionRun {
    id: String,
    #[serde(default)]
    ordinal: Option<u64>,
    #[serde(default)]
    user_message_id: Option<String>,
    // T3 names the run a continuation takes over by what started it: a person
    // or instrukt, its own usage-limit recovery, or its own restart.
    #[serde(default)]
    manual_continuation_of_run_id: Option<String>,
    #[serde(default)]
    usage_limit_continuation_of_run_id: Option<String>,
    #[serde(default)]
    restart_continuation_of_run_id: Option<String>,
    status: RunStatus,
    #[serde(default)]
    requested_at: Option<String>,
    #[serde(default)]
    started_at: Option<String>,
    #[serde(default)]
    completed_at: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectionMessage {
    id: String,
    role: String,
    text: String,
    #[serde(default)]
    run_id: Option<String>,
    #[serde(default)]
    created_at: Option<String>,
    /// The fields T3 records about the message's author.
    #[serde(flatten)]
    native: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectionRuntimeRequest {
    status: Option<String>,
}

fn obs(detail: impl Into<String>) -> RuntimeError {
    RuntimeError::Observation(detail.into())
}

fn parse_timestamp(value: &str, field: &str) -> Result<Timestamp, RuntimeError> {
    value
        .parse::<Timestamp>()
        .map_err(|e| obs(format!("invalid projection {field} timestamp: {e}")))
}

fn parse_opt_timestamp(
    value: Option<&str>,
    field: &str,
) -> Result<Option<Timestamp>, RuntimeError> {
    value
        .filter(|s| !s.is_empty())
        .map(|s| parse_timestamp(s, field))
        .transpose()
}

fn parse_input_id(raw: Option<&str>) -> Result<Option<InputId>, RuntimeError> {
    raw.filter(|s| !s.is_empty())
        .map(|id| InputId::parse(id).map_err(|e| obs(format!("invalid projection input id: {e}"))))
        .transpose()
}

impl ProjectionRun {
    fn continued_run(&self) -> Option<&str> {
        self.manual_continuation_of_run_id
            .as_deref()
            .or(self.usage_limit_continuation_of_run_id.as_deref())
            .or(self.restart_continuation_of_run_id.as_deref())
    }
}

/// The person's and other senders' messages of `run`, oldest first.
fn run_inputs<'a>(
    messages: &'a [ProjectionMessage],
    run: &ProjectionRun,
) -> Result<Vec<(Option<Timestamp>, &'a ProjectionMessage)>, RuntimeError> {
    let mut inputs = messages
        .iter()
        .filter(|message| message.role == "user" && message.run_id.as_deref() == Some(&run.id))
        .map(|message| {
            Ok((
                parse_opt_timestamp(message.created_at.as_deref(), "message createdAt")?,
                message,
            ))
        })
        .collect::<Result<Vec<_>, RuntimeError>>()?;
    inputs.sort_by_key(|(created, _)| *created);
    Ok(inputs)
}

/// The input that began `run`. A message that makes T3 start a running turn
/// over takes the opening's place in `userMessageId`. What began the run is
/// then its one message from before the run was requested, since everything
/// that joins a run is created after that.
fn opening_input_id(
    messages: &[ProjectionMessage],
    run: &ProjectionRun,
) -> Result<Option<InputId>, RuntimeError> {
    let named = run.user_message_id.as_deref();
    let Some(requested) = parse_opt_timestamp(run.requested_at.as_deref(), "requestedAt")? else {
        return parse_input_id(named);
    };
    let inputs = run_inputs(messages, run)?;
    if let Some((_, opening)) = inputs
        .iter()
        .find(|(created, _)| created.is_some_and(|created| created <= requested))
    {
        return parse_input_id(Some(&opening.id));
    }
    // The opening lies outside what T3 returned. A name that proves to be a
    // later message identifies whoever joined, not whose work this is.
    let replaced = inputs.iter().any(|(created, message)| {
        Some(message.id.as_str()) == named && created.is_some_and(|created| created > requested)
    });
    if replaced {
        Ok(None)
    } else {
        parse_input_id(named)
    }
}

/// `run` and every run it continues, latest first.
fn continuation_chain<'a>(
    runs: &'a [ProjectionRun],
    run: &'a ProjectionRun,
) -> Result<Vec<&'a ProjectionRun>, RuntimeError> {
    let mut chain = vec![run];
    let mut origin = run;
    while let Some(earlier) = origin.continued_run() {
        // A chain is never longer than the runs it is made of.
        if chain.len() > runs.len() {
            return Err(obs("a run continues itself"));
        }
        origin = runs
            .iter()
            .find(|candidate| candidate.id == earlier)
            .ok_or_else(|| obs("a continued run is missing from the projection"))?;
        chain.push(origin);
    }
    Ok(chain)
}

/// The input of the run at the start of the chain `run` continues; `None`
/// for a run that continues none.
fn continued_input(
    env: &ProjectionEnvelope,
    run: &ProjectionRun,
) -> Result<Option<InputId>, RuntimeError> {
    match continuation_chain(&env.runs, run)?.as_slice() {
        [_, .., first] => opening_input_id(&env.messages, first),
        _ => Ok(None),
    }
}

/// What a person typed into the thread over the whole chain `run` continues,
/// oldest first.
fn typed_inputs(
    env: &ProjectionEnvelope,
    run: &ProjectionRun,
) -> Result<Vec<TypedInput>, RuntimeError> {
    let mut typed = Vec::new();
    for run in continuation_chain(&env.runs, run)?.into_iter().rev() {
        for (_, message) in run_inputs(&env.messages, run)? {
            if typed_by_owner(&message.native)
                && let Ok(text) = OpeningText::try_from(message.text.clone())
                && let Some(input_id) = parse_input_id(Some(&message.id))?
            {
                typed.push(TypedInput { input_id, text });
            }
        }
    }
    Ok(typed)
}

fn decode_observed_turn(
    env: &ProjectionEnvelope,
    run: &ProjectionRun,
) -> Result<ObservedTurn, RuntimeError> {
    let run_id =
        RunId::parse(&run.id).map_err(|e| obs(format!("invalid projection run id: {e}")))?;
    let input_id = opening_input_id(&env.messages, run)?;
    let started_at = parse_opt_timestamp(run.started_at.as_deref(), "startedAt")?;
    let completed_at = parse_opt_timestamp(run.completed_at.as_deref(), "completedAt")?;
    let requested_at = parse_opt_timestamp(run.requested_at.as_deref(), "requestedAt")?;

    let state = match run.status {
        RunStatus::Preparing => TurnState::Preparing,
        RunStatus::Queued => TurnState::Queued,
        RunStatus::Starting | RunStatus::Running | RunStatus::Waiting => match started_at {
            Some(ts) => TurnState::Active { started_at: ts },
            None => TurnState::Preparing,
        },
        RunStatus::Completed => {
            let done =
                completed_at.ok_or_else(|| obs("completed run missing completedAt timestamp"))?;
            let start = started_at
                .or(requested_at)
                .ok_or_else(|| obs("completed run missing startedAt timestamp"))?;
            TurnState::Completed {
                started_at: start,
                completed_at: done,
            }
        }
        RunStatus::Failed
        | RunStatus::Interrupted
        | RunStatus::Cancelled
        | RunStatus::RolledBack => {
            let done = completed_at
                .or(requested_at)
                .ok_or_else(|| obs("failed run missing completedAt timestamp"))?;
            TurnState::Failed {
                started_at,
                completed_at: done,
            }
        }
    };

    Ok(ObservedTurn {
        run_id,
        input_id,
        continues: continued_input(env, run)?,
        state,
    })
}

fn sorted_runs(runs: &[ProjectionRun]) -> Vec<&ProjectionRun> {
    let mut indexed: Vec<(usize, &ProjectionRun)> = runs.iter().enumerate().collect();
    indexed.sort_by_key(|(idx, run)| (run.ordinal.unwrap_or(*idx as u64), *idx));
    indexed.into_iter().map(|(_, run)| run).collect()
}

fn opening_input_for(messages: &[ProjectionMessage], input_id: Option<&InputId>) -> OpeningInput {
    let Some(id) = input_id else {
        return OpeningInput::Unavailable;
    };
    let text = messages
        .iter()
        .find(|m| m.role == "user" && m.id == id.as_str())
        .map(|m| m.text.as_str());
    OpeningInput::from_text(text)
}

fn decode_envelope(raw: Value) -> Result<ProjectionEnvelope, RuntimeError> {
    serde_json::from_value(raw).map_err(|e| obs(format!("malformed thread projection: {e}")))
}

impl ProjectionThread {
    fn thread_id(&self) -> &str {
        self.id
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| self.thread_id.as_deref().filter(|s| !s.is_empty()))
            .unwrap_or_default()
    }
}

/// Validates that a returned `orchestration.getThreadProjection` names `expected_thread_id`.
pub(crate) fn verify_thread_exists(
    raw: Value,
    expected_thread_id: &str,
) -> Result<(), RuntimeError> {
    let env = decode_envelope(raw)?;
    if env.thread.thread_id() != expected_thread_id {
        return Err(obs("thread projection does not match requested identity"));
    }
    Ok(())
}

fn envelope_identity_and_presence(
    env: &ProjectionEnvelope,
    expected: &SessionRef,
) -> Result<(SessionRef, Presence), RuntimeError> {
    let thread_id = env.thread.thread_id();
    if thread_id.is_empty() {
        return Err(obs("incomplete thread identity in projection"));
    }
    if thread_id != expected.id.as_str() {
        return Err(obs(
            "thread projection response does not match the requested identity",
        ));
    }
    let session = SessionRef::parse(&format!("t3:{thread_id}"))
        .map_err(|e| obs(format!("invalid projected thread id: {e}")))?;
    let presence = if env
        .thread
        .deleted_at
        .as_deref()
        .is_some_and(|s| !s.is_empty())
    {
        Presence::Absent
    } else if env
        .thread
        .archived_at
        .as_deref()
        .is_some_and(|s| !s.is_empty())
        || env.thread.archived == Some(true)
    {
        Presence::Archived
    } else {
        Presence::Present
    };
    Ok((session, presence))
}

fn projection_pending_requests(env: &ProjectionEnvelope) -> u64 {
    env.runtime_requests
        .iter()
        .filter(|req| req.status.as_deref() == Some("pending"))
        .count() as u64
}

/// First stage of `read_state`: decodes metadata, runs, opening input, and
/// presence from `orchestration.getThreadProjection`. Non-present threads finish
/// without a second RPC; present threads combine with `orchestration.getThreadFamily`.
pub(crate) enum ProjectionRead {
    NonPresent(Thread),
    Present(PresentProjection),
}

pub(crate) struct PresentProjection {
    session: SessionRef,
    project_id: Option<String>,
    title: Option<String>,
    branch: Option<String>,
    worktree: Option<PathBuf>,
    provider: Option<String>,
    model: Option<String>,
    settled: bool,
    settled_at: Option<String>,
    run_id: Option<String>,
    recent_turns: Vec<ObservedTurn>,
    active_turn: Option<ActiveTurn>,
    activity: Option<NativeActivity>,
    pending_requests: u64,
}

/// Outcome when joining `orchestration.getThreadProjection` with
/// `orchestration.getThreadFamily`.
#[derive(Debug)]
pub(crate) enum FamilyJoinError {
    /// Transient split-snapshot disagreement caused by a concurrent state
    /// transition between the projection and family RPCs (a turn finishing
    /// between calls, or a thread archived/deleted between calls). Callers
    /// re-read both RPCs within a small bounded retry budget before failing closed.
    SplitSnapshot(RuntimeError),
    /// Structural, schema, or unrecognized-value error: fail closed immediately.
    Fatal(RuntimeError),
}

impl FamilyJoinError {
    pub(crate) fn into_runtime_error(self) -> RuntimeError {
        match self {
            Self::SplitSnapshot(err) | Self::Fatal(err) => err,
        }
    }
}

impl PresentProjection {
    /// Finishes decoding a present thread using T3's authoritative
    /// `OrchestrationV2ThreadShell` from `orchestration.getThreadFamily`.
    pub(crate) fn into_thread_with_family(self, family: Value) -> Result<Thread, FamilyJoinError> {
        let shell_row = match find_family_shell(&family, self.session.id.as_str()) {
            Ok(Some(row)) => row,
            Ok(None) => {
                return Err(FamilyJoinError::SplitSnapshot(obs(
                    "T3 thread family omitted live thread shell",
                )));
            }
            Err(err) => return Err(FamilyJoinError::Fatal(err)),
        };
        let branch = match shell_row.get("branch") {
            Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
            Some(Value::Null | Value::String(_)) => None,
            None => self.branch,
            Some(_) => {
                return Err(FamilyJoinError::Fatal(obs(
                    "malformed `branch` in T3 thread family shell",
                )));
            }
        };
        let worktree = match shell_row.get("worktreePath") {
            Some(Value::String(s)) if !s.is_empty() => Some(PathBuf::from(s)),
            Some(Value::Null | Value::String(_)) => None,
            None => self.worktree,
            Some(_) => {
                return Err(FamilyJoinError::Fatal(obs(
                    "malformed `worktreePath` in T3 thread family shell",
                )));
            }
        };
        let (presence, state, native_status, interrupted, active_turn) =
            if opt_timestamp_present(shell_row, "deletedAt").map_err(FamilyJoinError::Fatal)? {
                (
                    Presence::Absent,
                    SessionState::Gone,
                    "deleted".to_owned(),
                    false,
                    None,
                )
            } else if opt_timestamp_present(shell_row, "archivedAt")
                .map_err(FamilyJoinError::Fatal)?
            {
                (
                    Presence::Archived,
                    SessionState::Gone,
                    "archived".to_owned(),
                    false,
                    None,
                )
            } else {
                let shell = parse_live_shell(shell_row).map_err(FamilyJoinError::Fatal)?;
                let interrupted = shell.status == ThreadStatus::Interrupted;
                let (state, native_status) = shell.operational_state(self.pending_requests);
                (
                    Presence::Present,
                    state,
                    native_status,
                    interrupted,
                    self.active_turn,
                )
            };
        let split_turn_exit = presence == Presence::Present
            && active_turn.is_some()
            && matches!(
                state,
                SessionState::Waiting | SessionState::InputReady | SessionState::EndedFailed
            );
        let lifecycle =
            instrukt_runtime::ThreadLifecycle::from_observation(state, presence, active_turn)
                .map_err(|err| {
                    if split_turn_exit {
                        FamilyJoinError::SplitSnapshot(err)
                    } else {
                        FamilyJoinError::Fatal(err)
                    }
                })?;
        Ok(Thread {
            session: self.session,
            project_id: self.project_id,
            title: self.title,
            lifecycle,
            branch,
            worktree,
            provider: self.provider,
            model: self.model,
            interrupted,
            settled: self.settled,
            settled_at: self.settled_at,
            native_status,
            run_id: self.run_id,
            recent_turns: self.recent_turns,
            activity: self.activity,
        })
    }
}

/// Decodes a live `orchestration.getThreadProjection` payload prior to joining
/// with T3's authoritative `OrchestrationV2ThreadShell` for present threads.
pub(crate) fn decode_projection(
    raw: Value,
    expected: &SessionRef,
) -> Result<ProjectionRead, RuntimeError> {
    let env = decode_envelope(raw)?;
    let (session, presence) = envelope_identity_and_presence(&env, expected)?;

    let ordered_runs = sorted_runs(&env.runs);
    let mut recent_turns = Vec::with_capacity(ordered_runs.len());
    for run in &ordered_runs {
        recent_turns.push(decode_observed_turn(&env, run)?);
    }

    let pending_requests = projection_pending_requests(&env);

    let active_run = ordered_runs
        .iter()
        .rev()
        .find(|run| run.status.is_active())
        .copied();

    let active_turn = if presence == Presence::Present {
        if let Some(run) = active_run {
            let started_at = parse_opt_timestamp(run.started_at.as_deref(), "startedAt")?;
            if let Some(started_at) = started_at {
                let run_id = RunId::parse(&run.id)
                    .map_err(|e| obs(format!("invalid active run id: {e}")))?;
                let input_id = opening_input_id(&env.messages, run)?;
                let continues = continued_input(&env, run)?;
                let origin = continues.as_ref().or(input_id.as_ref());
                let opening_input = opening_input_for(&env.messages, origin);
                Some(ActiveTurn {
                    run_id,
                    input_id,
                    continues,
                    started_at,
                    opening_input,
                    typed: typed_inputs(&env, run)?,
                })
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    let settled = env.thread.settled_override.as_deref() == Some("settled")
        || env.thread.settled == Some(true);
    let provider = env
        .thread
        .model_selection
        .as_ref()
        .and_then(|s| s.instance_id.clone())
        .or_else(|| env.thread.provider_instance_id.clone());
    let model = env
        .thread
        .model_selection
        .as_ref()
        .and_then(|s| s.model.clone())
        .or_else(|| env.thread.model.clone());

    let activity = [
        env.thread.updated_at.as_deref(),
        env.thread.settled_at.as_deref(),
    ]
    .into_iter()
    .flatten()
    .map(|text| parse_timestamp(text, "activity"))
    .collect::<Result<Vec<_>, _>>()?
    .into_iter()
    .max()
    .map(|at| NativeActivity {
        at,
        source: "t3 updatedAt/settledAt".into(),
        meaning: "native latest activity or settling".into(),
    });

    let run_id = active_turn
        .as_ref()
        .map(|turn| turn.run_id.to_string())
        .or_else(|| ordered_runs.last().map(|run| run.id.clone()))
        .or_else(|| env.thread.active_run_id.clone())
        .or_else(|| env.thread.latest_run_id.clone());

    let worktree = env
        .thread
        .worktree_path
        .clone()
        .filter(|p| !p.as_os_str().is_empty());

    if presence != Presence::Present {
        let native_status = match presence {
            Presence::Absent => "deleted".to_owned(),
            Presence::Archived => "archived".to_owned(),
            Presence::Present => unreachable!(),
        };
        return Ok(ProjectionRead::NonPresent(Thread {
            session,
            project_id: env.thread.project_id,
            title: env.thread.title,
            lifecycle: instrukt_runtime::ThreadLifecycle::from_observation(
                SessionState::Gone,
                presence,
                None,
            )?,
            branch: env.thread.branch,
            worktree,
            provider,
            model,
            interrupted: false,
            settled,
            settled_at: env.thread.settled_at,
            native_status,
            run_id,
            recent_turns,
            activity,
        }));
    }

    Ok(ProjectionRead::Present(PresentProjection {
        session,
        project_id: env.thread.project_id,
        title: env.thread.title,
        branch: env.thread.branch,
        worktree,
        provider,
        model,
        settled,
        settled_at: env.thread.settled_at,
        run_id,
        recent_turns,
        active_turn,
        activity,
        pending_requests,
    }))
}

/// First stage of `observe_send`: checks presence, message acceptance, and
/// unended runs from `orchestration.getThreadProjection`. Only an unseen
/// message on a projection with no active run needs `orchestration.getThreadFamily`
/// to confirm whether the thread is truly idle or parked in a background wait.
pub(crate) enum SendRead {
    Decided(SendEvidence),
    NeedsShell(PendingSendCheck),
}

pub(crate) struct PendingSendCheck {
    session: SessionRef,
    pending_requests: u64,
}

impl PendingSendCheck {
    pub(crate) fn into_send_evidence_with_family(
        self,
        family: Value,
    ) -> Result<SendEvidence, FamilyJoinError> {
        let shell_row = match find_family_shell(&family, self.session.id.as_str()) {
            Ok(Some(row)) => row,
            Ok(None) => {
                return Err(FamilyJoinError::SplitSnapshot(obs(
                    "T3 thread family omitted live thread shell",
                )));
            }
            Err(err) => return Err(FamilyJoinError::Fatal(err)),
        };
        if opt_timestamp_present(shell_row, "deletedAt").map_err(FamilyJoinError::Fatal)? {
            return Ok(SendEvidence::Presence(Presence::Absent));
        }
        if opt_timestamp_present(shell_row, "archivedAt").map_err(FamilyJoinError::Fatal)? {
            return Ok(SendEvidence::Presence(Presence::Archived));
        }
        let shell = parse_live_shell(shell_row).map_err(FamilyJoinError::Fatal)?;
        let (state, _) = shell.operational_state(self.pending_requests);
        if matches!(state, SessionState::InputReady | SessionState::EndedFailed) {
            Ok(SendEvidence::IdleWithoutInput)
        } else {
            Ok(SendEvidence::Unresolved)
        }
    }
}

/// Evaluates `observe_send` from a live `orchestration.getThreadProjection`.
/// Restricts text matching strictly to `command_id.is_none()`.
pub(crate) fn decode_send_from_projection(
    raw: Value,
    session: &SessionRef,
    text: &str,
    command_id: Option<&str>,
) -> Result<SendRead, RuntimeError> {
    let env = decode_envelope(raw)?;
    let (session, presence) = envelope_identity_and_presence(&env, session)?;
    if presence != Presence::Present {
        return Ok(SendRead::Decided(SendEvidence::Presence(presence)));
    }
    let accepted = match command_id {
        Some(id) => env.messages.iter().any(|m| m.role == "user" && m.id == id),
        None => env
            .messages
            .iter()
            .any(|m| m.role == "user" && m.text == text),
    };
    if accepted {
        return Ok(SendRead::Decided(SendEvidence::Accepted));
    }
    let no_unended_run = !env.runs.iter().any(|run| run.status.is_unended());
    let pending_requests = projection_pending_requests(&env);
    if no_unended_run && pending_requests == 0 {
        Ok(SendRead::NeedsShell(PendingSendCheck {
            session,
            pending_requests,
        }))
    } else {
        Ok(SendRead::Decided(SendEvidence::Unresolved))
    }
}

fn message_input_state(
    msg: &ProjectionMessage,
    env: &ProjectionEnvelope,
) -> Result<InputState, RuntimeError> {
    let mut state = InputState::Accepted;
    if let Some(run_id) = msg.run_id.as_deref().filter(|s| !s.is_empty())
        && let Some(run) = env.runs.iter().find(|r| r.id == run_id)
    {
        // T3 appends steering messages before its steer effect runs. The run's
        // earlier start proves entry only for what began it, and for a message
        // T3 started it over with, which it then names in userMessageId.
        // Cancelled/failed queued runs without a parseable startedAt stay Accepted.
        let opening = opening_input_id(&env.messages, run)?;
        if (run.user_message_id.as_deref() == Some(msg.id.as_str())
            || opening.is_some_and(|opening| opening.as_str() == msg.id))
            && !run.status.is_prestart()
            && let Some(started) = run.started_at.as_deref().filter(|s| !s.is_empty())
        {
            parse_timestamp(started, "startedAt")?;
            state = InputState::Consumed;
        }
    }
    Ok(state)
}

/// Evaluates `observe_input` from a live `orchestration.getThreadProjection`.
pub(crate) fn decode_input_observation(
    raw: Value,
    session: &SessionRef,
    text: &str,
    now: Timestamp,
) -> Result<InputObservation, RuntimeError> {
    let env = decode_envelope(raw)?;
    let (_, presence) = envelope_identity_and_presence(&env, session)?;
    if presence != Presence::Present {
        return Err(RuntimeError::ThreadNotFound {
            thread_id: session.id.to_string(),
        });
    }
    let found = env
        .messages
        .iter()
        .rev()
        .find(|m| m.role == "user" && m.text == text);
    let (state, reference) = match found {
        Some(msg) => (
            message_input_state(msg, &env)?,
            msg.run_id.clone().filter(|s| !s.is_empty()),
        ),
        None => (InputState::Unknown, None),
    };
    Ok(InputObservation {
        state,
        reference,
        source: "T3 thread projection".into(),
        observed_at: now,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn session() -> SessionRef {
        SessionRef::parse("t3:thread-1").unwrap()
    }

    fn base_projection() -> Value {
        json!({
            "thread": {
                "id": "thread-1",
                "projectId": "proj-1",
                "title": "Acme conversation",
                "branch": "main",
                "worktreePath": null,
                "modelSelection": {"instanceId": "codex", "model": "gpt-5"},
                "archivedAt": null,
                "deletedAt": null,
                "settledOverride": null,
                "settledAt": null,
                "updatedAt": "2026-11-28T10:00:00Z"
            },
            "runs": [
                {
                    "id": "run-1",
                    "ordinal": 1,
                    "userMessageId": "cmd-1",
                    "status": "completed",
                    "requestedAt": "2026-11-28T09:50:00Z",
                    "startedAt": "2026-11-28T09:50:01Z",
                    "completedAt": "2026-11-28T09:51:00Z"
                },
                {
                    "id": "run-2",
                    "ordinal": 2,
                    "userMessageId": "cmd-2",
                    "status": "running",
                    "requestedAt": "2026-11-28T10:00:00Z",
                    "startedAt": "2026-11-28T10:00:02Z",
                    "completedAt": null
                }
            ],
            "messages": [
                {"id": "cmd-1", "role": "user", "text": "first turn", "runId": "run-1"},
                {"id": "cmd-2", "role": "user", "text": "second turn", "runId": "run-2"}
            ],
            "runtimeRequests": []
        })
    }

    fn base_family(status: &str) -> Value {
        json!({
            "snapshotSequence": 1,
            "threads": [{
                "id": "thread-1",
                "status": status,
                "activityRunStatus": null,
                "pendingRuntimeRequest": null,
                "pendingBackgroundTasks": [],
                "blockedOnThreadWait": false,
                "archivedAt": null,
                "deletedAt": null
            }]
        })
    }

    fn decode_pair(projection: Value, family: Value) -> Result<Thread, FamilyJoinError> {
        match decode_projection(projection, &session()).map_err(FamilyJoinError::Fatal)? {
            ProjectionRead::NonPresent(thread) => Ok(thread),
            ProjectionRead::Present(present) => present.into_thread_with_family(family),
        }
    }

    fn completed_parent_projection() -> Value {
        let mut proj = base_projection();
        proj["runs"] = json!([{
            "id": "run-1",
            "ordinal": 1,
            "userMessageId": "cmd-1",
            "status": "completed",
            "requestedAt": "2026-11-28T09:50:00Z",
            "startedAt": "2026-11-28T09:50:01Z",
            "completedAt": "2026-11-28T09:51:00Z"
        }]);
        proj["messages"] = json!([
            {"id": "cmd-1", "role": "user", "text": "first turn", "runId": "run-1"}
        ]);
        proj
    }

    #[test]
    fn decodes_active_turn_and_recent_turns_from_projection_and_shell() {
        let thread = decode_pair(base_projection(), base_family("running")).unwrap();
        assert_eq!(thread.presence(), Presence::Present);
        assert_eq!(thread.state(), SessionState::Running);
        assert_eq!(thread.native_status, "running");
        assert_eq!(thread.provider.as_deref(), Some("codex"));
        assert_eq!(thread.model.as_deref(), Some("gpt-5"));
        let active = thread.active_turn().expect("active turn");
        assert_eq!(active.run_id.as_str(), "run-2");
        assert_eq!(active.input_id.as_ref().map(InputId::as_str), Some("cmd-2"));
        assert_eq!(
            active.opening_input,
            OpeningInput::from_text(Some("second turn"))
        );
        assert_eq!(thread.recent_turns.len(), 2);
        assert!(matches!(
            thread.recent_turns[0].state,
            TurnState::Completed { .. }
        ));
        assert!(matches!(
            thread.recent_turns[1].state,
            TurnState::Active { .. }
        ));
    }

    fn typed(id: &str, text: &str, run: &str, at: &str) -> Value {
        json!({"id": id, "role": "user", "text": text, "runId": run, "createdAt": at,
               "createdBy": "user", "creationSource": "web"})
    }

    fn sent(id: &str, text: &str, run: &str, at: &str) -> Value {
        json!({"id": id, "role": "user", "text": text, "runId": run, "createdAt": at,
               "createdBy": "agent", "creationSource": "mcp"})
    }

    fn typed_ids(turn: &ActiveTurn) -> Vec<&str> {
        turn.typed
            .iter()
            .map(|input| input.input_id.as_str())
            .collect()
    }

    #[test]
    fn a_typed_message_that_starts_the_running_turn_over_leaves_it_its_opening_input() {
        let mut proj = base_projection();
        let opening = sent("cmd-2", "second turn", "run-2", "2026-11-28T10:00:00Z");
        let steer = typed("typed-1", "check it", "run-2", "2026-11-28T10:00:30Z");
        for user_message_id in ["cmd-2", "typed-1"] {
            proj["runs"][1]["userMessageId"] = json!(user_message_id);
            // The order T3 returns messages in decides nothing.
            proj["messages"] = json!([steer.clone(), opening.clone()]);
            let thread = decode_pair(proj.clone(), base_family("running")).unwrap();
            let active = thread.active_turn().unwrap();
            assert_eq!(active.origin().map(InputId::as_str), Some("cmd-2"));
            assert_eq!(
                active.opening_input,
                OpeningInput::from_text(Some("second turn"))
            );
            assert_eq!(typed_ids(active), ["typed-1"]);
            assert!(!active.begun_by_typing());
            assert_eq!(
                thread.recent_turns[1]
                    .input_id
                    .as_ref()
                    .map(InputId::as_str),
                Some("cmd-2")
            );
            let now: Timestamp = "2026-11-28T10:01:00Z".parse().unwrap();
            let seen =
                decode_input_observation(proj.clone(), &session(), "second turn", now).unwrap();
            assert_eq!(seen.state, InputState::Consumed);
        }

        // Without the opening message, the later one is not taken for it.
        proj["messages"] = json!([steer]);
        let thread = decode_pair(proj, base_family("running")).unwrap();
        let active = thread.active_turn().unwrap();
        assert_eq!(active.origin(), None);
        assert_eq!(active.opening_input, OpeningInput::Unavailable);
    }

    #[test]
    fn a_continuation_keeps_the_origin_and_everything_typed_over_its_chain() {
        let mut proj = base_projection();
        proj["runs"][0]["userMessageId"] = json!("typed-1");
        proj["runs"][1]["restartContinuationOfRunId"] = json!("run-1");
        // The first run continues an earlier one: the work went on twice.
        proj["runs"][0]["restartContinuationOfRunId"] = json!("run-0");
        let mut earliest = proj["runs"][0].clone();
        for (field, value) in [
            ("id", json!("run-0")),
            ("ordinal", json!(0)),
            ("userMessageId", json!("cmd-0")),
            ("restartContinuationOfRunId", Value::Null),
        ] {
            earliest[field] = value;
        }
        proj["runs"].as_array_mut().unwrap().insert(0, earliest);
        proj["messages"] = json!([
            sent("cmd-0", "first turn", "run-0", "2026-11-28T09:40:00Z"),
            {"id": "cmd-1", "role": "user", "text": "continue", "runId": "run-1",
             "createdAt": "2026-11-28T09:50:00Z", "createdBy": "system",
             "creationSource": "server"},
            typed("typed-1", "check it", "run-1", "2026-11-28T09:50:30Z"),
            {"id": "cmd-2", "role": "user", "text": "continue", "runId": "run-2",
             "createdAt": "2026-11-28T10:00:00Z", "createdBy": "system",
             "creationSource": "server"},
            typed("typed-2", "and that", "run-2", "2026-11-28T10:00:30Z"),
        ]);
        let thread = decode_pair(proj, base_family("running")).unwrap();
        let active = thread.active_turn().unwrap();
        assert_eq!(active.origin().map(InputId::as_str), Some("cmd-0"));
        assert_eq!(typed_ids(active), ["typed-1", "typed-2"]);
    }

    #[test]
    fn only_what_the_owner_types_in_a_client_counts_as_typed() {
        let at = "2026-11-28T10:00:00Z";
        let with = |field: &str, value: Value| {
            let mut message = typed("cmd-2", "second turn", "run-2", at);
            message[field] = value;
            message
        };
        let typed_by = |message: Value| {
            let mut proj = base_projection();
            proj["messages"][1] = message;
            let thread = decode_pair(proj, base_family("running")).unwrap();
            thread.active_turn().unwrap().begun_by_typing()
        };
        assert!(typed_by(typed("cmd-2", "second turn", "run-2", at)));
        assert!(typed_by(with("creationSource", json!("mobile"))));
        for other in [
            sent("cmd-2", "second turn", "run-2", at),
            json!({"id": "cmd-2", "role": "user", "text": "second turn", "runId": "run-2"}),
            with("creationSource", json!("mcp")),
            with("createdBy", json!("agent")),
            with("scheduledTaskId", json!("task-1")),
            with("context", json!({"guest": {"name": "Guest"}})),
            with("senderThreadId", json!("thread-2")),
            with("linkedSender", json!({"environmentId": "other"})),
            with("notification", json!({"source": "task"})),
            with("workflowScript", json!(true)),
        ] {
            assert!(!typed_by(other.clone()), "{other}");
        }
    }

    #[test]
    fn queued_or_preparing_run_has_no_active_turn_and_does_not_fabricate_started_at() {
        let mut proj = base_projection();
        proj["runs"] = json!([
            {
                "id": "run-q",
                "ordinal": 1,
                "userMessageId": "cmd-q",
                "status": "queued",
                "requestedAt": "2026-11-28T10:00:00Z",
                "startedAt": null,
                "completedAt": null
            }
        ]);
        let thread = decode_pair(proj, base_family("queued")).unwrap();
        assert_eq!(thread.state(), SessionState::Running);
        assert_eq!(thread.active_turn(), None);
        assert_eq!(thread.recent_turns.len(), 1);
        assert_eq!(thread.recent_turns[0].state, TurnState::Queued);
    }

    #[test]
    fn blank_opening_input_normalizes_to_unavailable() {
        let mut proj = base_projection();
        proj["messages"][1]["text"] = json!("   \n\t  ");
        let thread = decode_pair(proj, base_family("running")).unwrap();
        assert_eq!(
            thread.active_turn().unwrap().opening_input,
            OpeningInput::Unavailable
        );
    }

    #[test]
    fn cancelled_queued_run_with_null_started_at_stays_accepted_in_observe_input() {
        let mut proj = base_projection();
        proj["runs"] = json!([
            {
                "id": "run-c",
                "ordinal": 1,
                "userMessageId": "cmd-c",
                "status": "cancelled",
                "requestedAt": "2026-11-28T10:00:00Z",
                "startedAt": null,
                "completedAt": "2026-11-28T10:00:05Z"
            }
        ]);
        proj["messages"] = json!([
            {"id": "cmd-c", "role": "user", "text": "hello", "runId": "run-c"}
        ]);
        let now: Timestamp = "2026-11-28T10:01:00Z".parse().unwrap();
        let obs = decode_input_observation(proj, &session(), "hello", now).unwrap();
        assert_eq!(obs.state, InputState::Accepted);
    }

    #[test]
    fn observe_send_restricts_text_match_strictly_to_command_id_none_and_checks_shell() {
        let mut proj = completed_parent_projection();
        proj["messages"] = json!([
            {"id": "other-id", "role": "user", "text": "same text", "runId": "run-1"}
        ]);
        // With command_id = Some("expected-cmd"), matching text on a different message id is NOT Accepted.
        let SendRead::NeedsShell(pending) = decode_send_from_projection(
            proj.clone(),
            &session(),
            "same text",
            Some("expected-cmd"),
        )
        .unwrap() else {
            panic!("expected shell check for unseen message on completed projection");
        };
        assert_eq!(
            pending
                .into_send_evidence_with_family(base_family("completed"))
                .unwrap(),
            SendEvidence::IdleWithoutInput
        );
        // When the shell is waiting on delegated work, the send remains Unresolved rather than IdleWithoutInput.
        let SendRead::NeedsShell(pending) = decode_send_from_projection(
            proj.clone(),
            &session(),
            "same text",
            Some("expected-cmd"),
        )
        .unwrap() else {
            panic!("expected shell check");
        };
        let mut waiting_family = base_family("waiting");
        waiting_family["threads"][0]["pendingBackgroundTasks"] = json!([{"taskId": "bg-1"}]);
        assert_eq!(
            pending
                .into_send_evidence_with_family(waiting_family)
                .unwrap(),
            SendEvidence::Unresolved
        );
        // With command_id = None, matching text IS Accepted in one projection read.
        let SendRead::Decided(evidence) =
            decode_send_from_projection(proj, &session(), "same text", None).unwrap()
        else {
            panic!("matching text should decide without a shell read");
        };
        assert_eq!(evidence, SendEvidence::Accepted);
    }

    #[test]
    fn shell_waiting_and_wait_flags_decode_as_waiting_while_active_runs_decode_as_running() {
        // Real T3 shape: last run completed, shell status is `waiting` with pendingBackgroundTasks.
        let mut waiting = base_family("waiting");
        waiting["threads"][0]["pendingBackgroundTasks"] = json!([{"taskId": "bg-1"}]);
        let thread = decode_pair(completed_parent_projection(), waiting).unwrap();
        assert_eq!(thread.state(), SessionState::Waiting);
        assert_eq!(thread.native_status, "waiting");
        assert_eq!(thread.active_turn(), None);

        // Passive watch: shell status is `waiting` with no active run, no background tasks, not blocked.
        let thread = decode_pair(completed_parent_projection(), base_family("waiting")).unwrap();
        assert_eq!(thread.state(), SessionState::Waiting);
        assert_eq!(thread.native_status, "waiting");
        assert_eq!(thread.active_turn(), None);

        // Even if shell status is `idle`/`completed`, pendingBackgroundTasks or blockedOnThreadWait
        // decode as Waiting, while non-null activityRunStatus trumps Waiting and decodes as Running.
        let mut with_bg = base_family("completed");
        with_bg["threads"][0]["pendingBackgroundTasks"] = json!([{"taskId": "bg-1"}]);
        let thread = decode_pair(completed_parent_projection(), with_bg).unwrap();
        assert_eq!(thread.state(), SessionState::Waiting);
        assert_eq!(thread.native_status, "waiting");

        let mut blocked = base_family("idle");
        blocked["threads"][0]["blockedOnThreadWait"] = json!(true);
        let thread = decode_pair(completed_parent_projection(), blocked).unwrap();
        assert_eq!(thread.state(), SessionState::Waiting);
        assert_eq!(thread.native_status, "waiting");

        let mut act = base_family("waiting");
        act["threads"][0]["activityRunStatus"] = json!("preparing");
        let thread = decode_pair(completed_parent_projection(), act).unwrap();
        assert_eq!(thread.state(), SessionState::Running);
        assert_eq!(thread.native_status, "preparing");

        // Split-snapshot race: projection still has an active run, shell transitioned to waiting -> SplitSnapshot.
        assert!(matches!(
            decode_pair(base_projection(), base_family("waiting")),
            Err(FamilyJoinError::SplitSnapshot(RuntimeError::Observation(_)))
        ));

        // When all background work clears and status is completed, the thread is InputReady.
        let thread = decode_pair(completed_parent_projection(), base_family("completed")).unwrap();
        assert_eq!(thread.state(), SessionState::InputReady);
        assert_eq!(thread.native_status, "completed");
    }

    #[test]
    fn shell_pending_input_failed_and_non_present_keep_their_own_states() {
        // Pending runtime request takes precedence over waiting/background tasks.
        let mut req = base_family("waiting");
        req["threads"][0]["pendingRuntimeRequest"] = json!({"id": "req-1"});
        req["threads"][0]["pendingBackgroundTasks"] = json!([{"taskId": "bg-1"}]);
        let thread = decode_pair(completed_parent_projection(), req).unwrap();
        assert_eq!(thread.state(), SessionState::NeedsInput);

        // Failed end stays EndedFailed even if stale background tasks remain.
        let mut failed = base_family("failed");
        failed["threads"][0]["pendingBackgroundTasks"] = json!([{"taskId": "bg-1"}]);
        let thread = decode_pair(completed_parent_projection(), failed).unwrap();
        assert_eq!(thread.state(), SessionState::EndedFailed);

        // Archived projection finishes without needing a family shell.
        let mut archived = completed_parent_projection();
        archived["thread"]["archivedAt"] = json!("2026-11-28T10:05:00Z");
        let ProjectionRead::NonPresent(thread) = decode_projection(archived, &session()).unwrap()
        else {
            panic!("archived projection must not require a family shell read");
        };
        assert_eq!(thread.presence(), Presence::Archived);
        assert_eq!(thread.state(), SessionState::Gone);

        // Archived shell returned by family also decodes as Archived/Gone.
        let mut arch_family = base_family("running");
        arch_family["threads"][0]["archivedAt"] = json!("2026-11-28T10:05:00Z");
        let thread = decode_pair(completed_parent_projection(), arch_family).unwrap();
        assert_eq!(thread.presence(), Presence::Archived);
        assert_eq!(thread.state(), SessionState::Gone);
    }

    #[test]
    fn malformed_missing_or_disagreeing_shell_fails_closed_with_exact_classification() {
        // Unknown status on shell -> Fatal (never retried)
        assert!(matches!(
            decode_pair(
                completed_parent_projection(),
                base_family("brand_new_status")
            ),
            Err(FamilyJoinError::Fatal(RuntimeError::Observation(_)))
        ));
        // Missing shell row (valid empty threads[]) -> SplitSnapshot (bounded re-read, then fail closed)
        assert!(matches!(
            decode_pair(
                completed_parent_projection(),
                json!({"snapshotSequence": 1, "threads": []})
            ),
            Err(FamilyJoinError::SplitSnapshot(RuntimeError::Observation(_)))
        ));
        // Malformed pendingBackgroundTasks / blockedOnThreadWait -> Fatal
        let mut bad_bg = base_family("completed");
        bad_bg["threads"][0]["pendingBackgroundTasks"] = json!("not-an-array");
        assert!(matches!(
            decode_pair(completed_parent_projection(), bad_bg),
            Err(FamilyJoinError::Fatal(RuntimeError::Observation(_)))
        ));
        let mut bad_wait = base_family("completed");
        bad_wait["threads"][0]["blockedOnThreadWait"] = json!("yes");
        assert!(matches!(
            decode_pair(completed_parent_projection(), bad_wait),
            Err(FamilyJoinError::Fatal(RuntimeError::Observation(_)))
        ));
        // Split-snapshot race: projection still has an active run, shell already says completed -> SplitSnapshot
        assert!(matches!(
            decode_pair(base_projection(), base_family("completed")),
            Err(FamilyJoinError::SplitSnapshot(RuntimeError::Observation(_)))
        ));
    }

    #[test]
    fn shell_worktree_and_branch_stay_consistent_with_shell_status_across_preparation_completion() {
        // Projection observed while worktree was still preparing (`worktreePath: null`),
        // then preparation finished before `getThreadFamily` returned `running` + `worktreePath`.
        let mut proj = base_projection();
        proj["thread"]["worktreePath"] = Value::Null;
        proj["thread"]["branch"] = json!("parser/work");
        proj["runs"] = json!([{
            "id": "run-1",
            "ordinal": 1,
            "userMessageId": "cmd-1",
            "status": "preparing",
            "requestedAt": "2026-11-28T10:00:00Z",
            "startedAt": null,
            "completedAt": null
        }]);
        let mut family = base_family("running");
        family["threads"][0]["branch"] = json!("parser/work");
        family["threads"][0]["worktreePath"] = json!("/repo/.worktrees/parser");
        let thread = decode_pair(proj, family).unwrap();
        assert_eq!(thread.state(), SessionState::Running);
        assert_eq!(thread.native_status, "running");
        assert_eq!(thread.branch.as_deref(), Some("parser/work"));
        assert_eq!(
            thread.worktree.as_deref(),
            Some(std::path::Path::new("/repo/.worktrees/parser"))
        );
    }
}
