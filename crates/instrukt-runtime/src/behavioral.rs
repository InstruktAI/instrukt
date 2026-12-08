//! Optional non-live behavioral-activity source contract
//! (`project/instrukt/spec/feature/runtime/adapter`,
//! `project/instrukt/spec/feature/work/runtime-activity`).
//!
//! Reads compact, sanitized behavioral facts from a runtime's durable store off
//! the command path. Adapters strip raw command arguments, diffs, outputs,
//! search queries, and tool payloads before returning [`RuntimeAct`] values.

use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

use instrukt_core::ids::SessionRef;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::cold_text::{SourceError, SourceIncarnation};
use crate::purge::ExecutionRevision;

/// Closed kinds of runtime acts retained by behavioral activity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeActKind {
    CommandExecution,
    FileChange,
    FileSearch,
    WebSearch,
    ToolCall,
}

impl RuntimeActKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CommandExecution => "command_execution",
            Self::FileChange => "file_change",
            Self::FileSearch => "file_search",
            Self::WebSearch => "web_search",
            Self::ToolCall => "tool_call",
        }
    }
}

impl fmt::Display for RuntimeActKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for RuntimeActKind {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "command_execution" => Ok(Self::CommandExecution),
            "file_change" => Ok(Self::FileChange),
            "file_search" => Ok(Self::FileSearch),
            "web_search" => Ok(Self::WebSearch),
            "tool_call" => Ok(Self::ToolCall),
            _ => Err(()),
        }
    }
}

/// Terminal status of one runtime act.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeActStatus {
    Completed,
    Failed,
    Cancelled,
    Unknown,
}

impl RuntimeActStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Unknown => "unknown",
        }
    }
}

impl fmt::Display for RuntimeActStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for RuntimeActStatus {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "completed" => Ok(Self::Completed),
            "failed" => Ok(Self::Failed),
            "cancelled" => Ok(Self::Cancelled),
            "unknown" => Ok(Self::Unknown),
            _ => Err(()),
        }
    }
}

/// One compact, sanitized behavioral act captured from a runtime's durable store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeAct {
    pub native_item_id: String,
    pub kind: RuntimeActKind,
    pub target: Option<String>,
    pub status: RuntimeActStatus,
    pub exit_code: Option<i32>,
    pub occurred_at: Timestamp,
}

/// All compact behavioral facts observed for one runtime session at one exact
/// [`ExecutionRevision`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionActivity {
    pub session: SessionRef,
    pub checkout: PathBuf,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub model_version: Option<String>,
    pub execution_revision: ExecutionRevision,
    pub settled: bool,
    pub acts: Vec<RuntimeAct>,
}

/// Opaque cursor returned by [`BehavioralActivitySource::read_changes`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ActivityPosition(pub String);

impl ActivityPosition {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One bounded batch of changed sessions from a runtime's behavioral source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityBatch {
    pub incarnation: SourceIncarnation,
    pub sessions: Vec<SessionActivity>,
    pub next_position: ActivityPosition,
    pub more: bool,
}

/// Optional non-live runtime source supplying compact behavioral facts and
/// exact execution revisions for thread retention.
pub trait BehavioralActivitySource: Send + Sync {
    /// Per-home source identity matching `ExecutionCoverage.source` produced by
    /// native purge observation.
    fn source_identity(&self) -> &str;

    /// Reads up to `limit` sessions belonging to `checkouts` that changed after
    /// `after` (inclusive of deleted fork-source ancestors), computing each
    /// session's exact [`ExecutionRevision`] in the same consistent read.
    fn read_changes(
        &self,
        checkouts: &[PathBuf],
        after: Option<&ActivityPosition>,
        limit: usize,
    ) -> Result<ActivityBatch, SourceError>;
}
