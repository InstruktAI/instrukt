//! Runtime-neutral data types for threads, turns, launches, readiness, and capabilities.
use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use instrukt_core::config::{AgentSelection, HarnessKind};
use instrukt_core::ids::{InputId, ProviderInstanceId, RunId, SessionRef};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

pub const RUNTIME_COMMAND_TIMEOUT: Duration = Duration::from_secs(120);

/// Closed five-state session lifecycle observed through a runtime adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SessionState {
    #[serde(rename = "running")]
    Running,
    #[serde(rename = "needs-input")]
    NeedsInput,
    #[serde(rename = "input-ready")]
    InputReady,
    #[serde(rename = "ended failed")]
    EndedFailed,
    #[serde(rename = "gone")]
    Gone,
}

impl SessionState {
    pub const ALL: [Self; 5] = [
        Self::Running,
        Self::NeedsInput,
        Self::InputReady,
        Self::EndedFailed,
        Self::Gone,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::NeedsInput => "needs-input",
            Self::InputReady => "input-ready",
            Self::EndedFailed => "ended failed",
            Self::Gone => "gone",
        }
    }
}

impl fmt::Display for SessionState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for SessionState {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::ALL.into_iter().find(|x| x.as_str() == s).ok_or(())
    }
}

/// What the runtime established about this thread's identity.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Presence {
    #[default]
    Present,
    Archived,
    Absent,
}

/// Opening user input of an active turn; blank or missing native text normalizes to `Unavailable`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "text", rename_all = "snake_case")]
pub enum OpeningInput {
    Text(OpeningText),
    Unavailable,
}

/// Nonblank opening input. Its private payload and deserializer share validation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct OpeningText(String);

impl TryFrom<String> for OpeningText {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        if text.trim().is_empty() {
            Err("opening input text must not be blank")
        } else {
            Ok(Self(text))
        }
    }
}

impl<'de> Deserialize<'de> for OpeningText {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::try_from(String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

impl OpeningText {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl OpeningInput {
    pub fn from_text(text: Option<&str>) -> Self {
        text.and_then(|text| OpeningText::try_from(text.to_owned()).ok())
            .map_or(Self::Unavailable, Self::Text)
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text.as_str()),
            Self::Unavailable => None,
        }
    }
}

/// Structured lifecycle state of a single runtime turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum TurnState {
    Preparing,
    Queued,
    Active {
        started_at: Timestamp,
    },
    Completed {
        started_at: Timestamp,
        completed_at: Timestamp,
    },
    Failed {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        started_at: Option<Timestamp>,
        completed_at: Timestamp,
    },
}

/// The currently active (started, non-terminal) turn on a thread, when present.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveTurn {
    pub run_id: RunId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_id: Option<InputId>,
    pub started_at: Timestamp,
    pub opening_input: OpeningInput,
}

/// One turn reported in a thread's bounded recent-turns window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservedTurn {
    pub run_id: RunId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_id: Option<InputId>,
    pub state: TurnState,
}

/// How a new worktree request resolves its starting commit
/// (`project/instrukt/spec/domain/runtime`, "Local commit placement").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorktreeResolution {
    /// Preserves the runtime's own default origin-resolution policy.
    Unspecified,
    /// Resolve from an exact full commit object ID already present locally in
    /// the registered checkout, without fetching or substituting from origin.
    LocalCommit,
}

/// Validated starting point for a new worktree request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeStart {
    Unspecified { from: String, base: String },
    LocalCommit(instrukt_core::ids::CommitSha),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawWorktreeRequest", into = "RawWorktreeRequest")]
pub struct WorktreeRequest {
    pub branch: String,
    pub start: WorktreeStart,
}

impl WorktreeRequest {
    pub fn unspecified(
        from: impl Into<String>,
        base: impl Into<String>,
        branch: impl Into<String>,
    ) -> Self {
        Self {
            branch: branch.into(),
            start: WorktreeStart::Unspecified {
                from: from.into(),
                base: base.into(),
            },
        }
    }

    pub fn local_commit(commit: instrukt_core::ids::CommitSha, branch: impl Into<String>) -> Self {
        Self {
            branch: branch.into(),
            start: WorktreeStart::LocalCommit(commit),
        }
    }

    pub fn resolution(&self) -> WorktreeResolution {
        match &self.start {
            WorktreeStart::Unspecified { .. } => WorktreeResolution::Unspecified,
            WorktreeStart::LocalCommit(_) => WorktreeResolution::LocalCommit,
        }
    }

    pub fn from(&self) -> &str {
        match &self.start {
            WorktreeStart::Unspecified { from, .. } => from.as_str(),
            WorktreeStart::LocalCommit(sha) => sha.as_str(),
        }
    }

    pub fn base(&self) -> &str {
        match &self.start {
            WorktreeStart::Unspecified { base, .. } => base.as_str(),
            WorktreeStart::LocalCommit(sha) => sha.as_str(),
        }
    }

    pub fn local_commit_sha(&self) -> Option<&instrukt_core::ids::CommitSha> {
        match &self.start {
            WorktreeStart::LocalCommit(sha) => Some(sha),
            WorktreeStart::Unspecified { .. } => None,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct RawWorktreeRequest {
    from: String,
    base: String,
    branch: String,
    resolution: WorktreeResolution,
}

impl TryFrom<RawWorktreeRequest> for WorktreeRequest {
    type Error = String;

    fn try_from(raw: RawWorktreeRequest) -> Result<Self, Self::Error> {
        match raw.resolution {
            WorktreeResolution::Unspecified => {
                Ok(Self::unspecified(raw.from, raw.base, raw.branch))
            }
            WorktreeResolution::LocalCommit => {
                let sha = instrukt_core::ids::CommitSha::parse(&raw.base)
                    .map_err(|e| format!("local_commit worktree requires full commit SHA: {e}"))?;
                if raw.from != sha.as_str() {
                    return Err(format!(
                        "local_commit worktree `from` (`{}`) must equal full commit SHA `{}`",
                        raw.from,
                        sha.as_str()
                    ));
                }
                Ok(Self::local_commit(sha, raw.branch))
            }
        }
    }
}

impl From<WorktreeRequest> for RawWorktreeRequest {
    fn from(value: WorktreeRequest) -> Self {
        let resolution = value.resolution();
        let (from, base) = match value.start {
            WorktreeStart::Unspecified { from, base } => (from, base),
            WorktreeStart::LocalCommit(sha) => {
                let s = sha.as_str().to_owned();
                (s.clone(), s)
            }
        };
        Self {
            from,
            base,
            branch: value.branch,
            resolution,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LaunchRuntimeMode {
    ApprovalRequired,
    AutoAcceptEdits,
    Auto,
    FullAccess,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LaunchInteractionMode {
    Plan,
    Default,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedLaunchModes {
    pub runtime: LaunchRuntimeMode,
    pub interaction: LaunchInteractionMode,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeLaunch {
    pub command_id: String,
    pub thread_id: String,
    pub project_id: String,
    pub existing_worktree: Option<PathBuf>,
}

/// One file handed over in memory with a turn's text. Deliberately omits
/// `Serialize` and `Deserialize` so file bytes cannot enter persisted launch
/// records (`RuntimeStart`) or SQLite state by type construction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnFile {
    pub name: String,
    pub media_type: String,
    pub bytes: Arc<[u8]>,
}

/// Persisted launch inputs. Deliberately omits `deny_unknown_fields` so legacy
/// records carrying `$.observed_session` or `$.replaced_session` remain readable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeStart {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_modes: Option<ResolvedLaunchModes>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_launch: Option<NativeLaunch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<AgentSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_evidence: Option<String>,
    pub checkout: PathBuf,
    pub key: String,
    pub title: String,
    pub brief: String,
    pub worktree: Option<WorktreeRequest>,
    /// Current role choices for a possible fresh launch. Only the chosen
    /// model is part of the durable capture.
    #[serde(skip)]
    pub candidates: Option<Vec<AgentSelection>>,
}

/// Readable labels are presentation, independent of durable object identity.
pub fn thread_title(label: &str, _key: &str) -> String {
    label.to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeActivity {
    pub at: Timestamp,
    pub source: String,
    pub meaning: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thread {
    pub session: SessionRef,
    pub project_id: Option<String>,
    pub title: Option<String>,
    pub semantic_key: Option<String>,
    #[serde(flatten)]
    pub lifecycle: crate::ThreadLifecycle,
    pub branch: Option<String>,
    pub worktree: Option<PathBuf>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub interrupted: bool,
    pub settled: bool,
    pub settled_at: Option<String>,
    pub native_status: String,
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_turns: Vec<ObservedTurn>,
    pub activity: Option<NativeActivity>,
    pub native_details: serde_json::Value,
}

impl Thread {
    pub fn state(&self) -> SessionState {
        self.lifecycle.state()
    }

    pub fn presence(&self) -> Presence {
        self.lifecycle.presence()
    }

    pub fn active_turn(&self) -> Option<&ActiveTurn> {
        self.lifecycle.active_turn()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub role: String,
    pub text: String,
    pub run_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conversation {
    pub session: SessionRef,
    pub messages: Vec<Message>,
    pub limit: usize,
    pub bounded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    ColdTextSource,
    CreateWorktree,
    AttachWorktree,
    Link,
    Notify,
    AgentSelection,
    InputConsumption,
    AssignmentEvidence,
    ConfiguredRuntimes,
    Purge,
    WorktreeActivity,
    BehavioralActivity,
}

impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ColdTextSource => "cold conversation text mirror",
            Self::CreateWorktree => "worktree creation",
            Self::AttachWorktree => "worktree attachment",
            Self::Link => "link",
            Self::Notify => "notification",
            Self::AgentSelection => "agent/model selection",
            Self::InputConsumption => "input consumption observation",
            Self::AssignmentEvidence => "assignment evidence recovery",
            Self::ConfiguredRuntimes => "configured agent runtimes",
            Self::Purge => "guarded thread content purge",
            Self::WorktreeActivity => "worktree-activity",
            Self::BehavioralActivity => "behavioral activity",
        })
    }
}

/// Whether a runtime observes active session work inside a target worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeActivity {
    Idle,
    Active { session: SessionRef, reason: String },
}

/// Whether `RuntimeAdapter::execution_root` only reads or also creates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionRootMode {
    Check,
    Ensure,
}

/// The runtime project of one execution root, as the runtime holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionRootStatus {
    pub project_id: Option<String>,
    pub created: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryRealization {
    Steering,
    Queued,
    EntryOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputState {
    Unknown,
    Accepted,
    Consumed,
}

/// The runtime's reconciliation of one exact send attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendEvidence {
    Accepted,
    Rejected,
    IdleWithoutInput,
    Unresolved,
    Presence(Presence),
}

/// Runtime-owned input evidence, independent of transcript/run-id representation.
#[derive(Debug, Clone)]
pub struct InputObservation {
    pub state: InputState,
    pub reference: Option<String>,
    pub source: String,
    pub observed_at: Timestamp,
}

#[derive(Debug, Clone)]
pub struct AssignmentEvidence {
    pub opening: String,
    pub waiting: Option<String>,
    pub source: String,
    pub observed_at: Timestamp,
}

/// A provider snapshot with the time it was observed.
pub struct ObservedSnapshot {
    pub snapshot: ProviderSnapshot,
    pub at: Timestamp,
}

/// Adapter-translated provider facts; expiry and selection belong to runner policy.
pub struct ProviderSnapshot {
    pub providers: Vec<ProviderFacts>,
    pub native_picks: Vec<String>,
}

pub struct ProviderFacts {
    pub instance: ProviderInstanceId,
    pub kind: Option<HarnessKind>,
    pub unavailable_reason: Option<String>,
    pub models: Vec<ReportedModel>,
    pub usage: Vec<UsageWindow>,
}

pub struct ReportedModel {
    pub name: String,
    pub aliases: Vec<String>,
}

pub struct UsageWindow {
    pub id: String,
    pub used_percent: f64,
    pub resets_at: Option<Timestamp>,
    pub model_family: Option<String>,
}

/// Capacity evidence from an actual run, attributed to its execution selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapacityOutcome {
    pub run: String,
    pub instance: ProviderInstanceId,
    pub model: String,
    /// Failure event time, or the start of a run confirmed successful.
    pub at: jiff::Timestamp,
    pub result: CapacityResult,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CapacityResult {
    Succeeded,
    QuotaExhausted { resets_at: Option<jiff::Timestamp> },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionOperation {
    ThreadStart,
    NativeDelegation,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_input_rejects_none_and_whitespace_only_text() {
        assert_eq!(OpeningInput::from_text(None), OpeningInput::Unavailable);
        assert_eq!(OpeningInput::from_text(Some("")), OpeningInput::Unavailable);
        assert_eq!(
            OpeningInput::from_text(Some("   \n\t  ")),
            OpeningInput::Unavailable
        );
        assert!(matches!(
            OpeningInput::from_text(Some("  hello\n")),
            OpeningInput::Text(_)
        ));
    }

    #[test]
    fn opening_input_wire_refuses_a_blank_text_variant() {
        assert!(
            serde_json::from_value::<OpeningInput>(serde_json::json!({
                "kind": "text", "text": ""
            }))
            .is_err()
        );
    }

    #[test]
    fn thread_wire_refuses_an_active_turn_on_an_idle_session() {
        let wire = serde_json::json!({
            "session": "test:thread-1", "state": "input-ready", "presence": "present",
            "interrupted": false, "settled": false, "native_status": "idle", "native_details": null,
            "active_turn": {"run_id": "run-1", "input_id": "input-1",
                "started_at": "2026-11-28T10:00:00Z", "opening_input": {"kind": "unavailable"}}
        });
        assert!(serde_json::from_value::<Thread>(wire).is_err());
    }

    #[test]
    fn active_thread_wire_keeps_its_flat_lifecycle_fields() {
        let wire = serde_json::json!({
            "session": "test:thread-1", "state": "running", "presence": "present",
            "interrupted": false, "settled": false, "native_status": "running", "native_details": null,
            "active_turn": {"run_id": "run-1", "input_id": "input-1",
                "started_at": "2026-11-28T10:00:00Z", "opening_input": {"kind": "unavailable"}}
        });
        let thread: Thread = serde_json::from_value(wire.clone()).unwrap();
        let encoded = serde_json::to_value(thread).unwrap();
        assert_eq!(encoded["state"], wire["state"]);
        assert_eq!(encoded["presence"], wire["presence"]);
        assert_eq!(encoded["active_turn"], wire["active_turn"]);
    }

    #[test]
    fn session_state_closed_five_state_vocabulary_round_trips() {
        let expected = [
            (SessionState::Running, "running"),
            (SessionState::NeedsInput, "needs-input"),
            (SessionState::InputReady, "input-ready"),
            (SessionState::EndedFailed, "ended failed"),
            (SessionState::Gone, "gone"),
        ];
        assert_eq!(SessionState::ALL.len(), expected.len());
        for (state, wire) in expected {
            assert_eq!(state.as_str(), wire);
            assert_eq!(state.to_string(), wire);
            assert_eq!(wire.parse::<SessionState>(), Ok(state));
            let json = serde_json::to_string(&state).unwrap();
            assert_eq!(json, format!("\"{wire}\""));
            assert_eq!(serde_json::from_str::<SessionState>(&json).unwrap(), state);
        }
        assert!("unknown".parse::<SessionState>().is_err());
    }

    #[test]
    fn turn_state_payloads_round_trip() {
        let t1: Timestamp = "2026-11-28T10:00:00Z".parse().unwrap();
        let t2: Timestamp = "2026-11-28T10:01:00Z".parse().unwrap();
        let states = [
            TurnState::Preparing,
            TurnState::Queued,
            TurnState::Active { started_at: t1 },
            TurnState::Completed {
                started_at: t1,
                completed_at: t2,
            },
            TurnState::Failed {
                started_at: None,
                completed_at: t2,
            },
            TurnState::Failed {
                started_at: Some(t1),
                completed_at: t2,
            },
        ];
        for state in states {
            let json = serde_json::to_string(&state).unwrap();
            assert_eq!(serde_json::from_str::<TurnState>(&json).unwrap(), state);
        }
    }

    #[test]
    fn local_commit_worktree_request_rejects_abbreviated_base_at_deserialize() {
        let json =
            r#"{"from":"abc1234","base":"abc1234","branch":"s/work","resolution":"local_commit"}"#;
        assert!(serde_json::from_str::<WorktreeRequest>(json).is_err());
    }

    #[test]
    fn local_commit_worktree_request_round_trips_full_commit_sha() {
        let sha = instrukt_core::ids::CommitSha::parse("0123456789abcdef0123456789abcdef01234567");
        assert!(sha.is_ok());
        if let Ok(sha) = sha {
            let req = WorktreeRequest::local_commit(sha.clone(), "s/work");
            let json = serde_json::to_string(&req);
            assert!(json.is_ok());
            if let Ok(json) = json {
                let decoded = serde_json::from_str::<WorktreeRequest>(&json);
                assert_eq!(decoded.ok(), Some(req));
            }
        }
    }
}
