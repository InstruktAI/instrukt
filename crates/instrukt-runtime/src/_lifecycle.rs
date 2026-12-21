//! Correlated session presence, activity and active-turn observations.
use serde::{Deserialize, Serialize};

use crate::{ActiveTurn, Presence, RuntimeError, SessionState};

/// Active turns can only belong to present running or input-waiting sessions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "LifecycleWire", into = "LifecycleWire")]
pub enum ThreadLifecycle {
    Running { active_turn: Option<ActiveTurn> },
    Waiting,
    NeedsInput { active_turn: Option<ActiveTurn> },
    InputReady,
    EndedFailed,
    Gone,
    Archived,
    Absent,
}

impl ThreadLifecycle {
    /// Translate independently supplied adapter facts at their observation boundary.
    pub fn from_observation(
        state: SessionState,
        presence: Presence,
        active_turn: Option<ActiveTurn>,
    ) -> Result<Self, RuntimeError> {
        match (presence, state, active_turn) {
            (Presence::Present, SessionState::Running, active_turn) => {
                Ok(Self::Running { active_turn })
            }
            (Presence::Present, SessionState::Waiting, None) => Ok(Self::Waiting),
            (Presence::Present, SessionState::NeedsInput, active_turn) => {
                Ok(Self::NeedsInput { active_turn })
            }
            (Presence::Present, SessionState::InputReady, None) => Ok(Self::InputReady),
            (Presence::Present, SessionState::EndedFailed, None) => Ok(Self::EndedFailed),
            (Presence::Present, SessionState::Gone, None) => Ok(Self::Gone),
            (Presence::Archived, SessionState::Gone, None) => Ok(Self::Archived),
            (Presence::Absent, SessionState::Gone, None) => Ok(Self::Absent),
            _ => Err(RuntimeError::Observation(
                "thread presence, state and active turn disagree".into(),
            )),
        }
    }

    pub fn state(&self) -> SessionState {
        match self {
            Self::Running { .. } => SessionState::Running,
            Self::Waiting => SessionState::Waiting,
            Self::NeedsInput { .. } => SessionState::NeedsInput,
            Self::InputReady => SessionState::InputReady,
            Self::EndedFailed => SessionState::EndedFailed,
            Self::Gone | Self::Archived | Self::Absent => SessionState::Gone,
        }
    }

    pub fn presence(&self) -> Presence {
        match self {
            Self::Archived => Presence::Archived,
            Self::Absent => Presence::Absent,
            _ => Presence::Present,
        }
    }

    pub fn active_turn(&self) -> Option<&ActiveTurn> {
        match self {
            Self::Running { active_turn } | Self::NeedsInput { active_turn } => {
                active_turn.as_ref()
            }
            _ => None,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct LifecycleWire {
    state: SessionState,
    #[serde(default)]
    presence: Presence,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    active_turn: Option<ActiveTurn>,
}

impl TryFrom<LifecycleWire> for ThreadLifecycle {
    type Error = RuntimeError;

    fn try_from(wire: LifecycleWire) -> Result<Self, Self::Error> {
        Self::from_observation(wire.state, wire.presence, wire.active_turn)
    }
}

impl From<ThreadLifecycle> for LifecycleWire {
    fn from(lifecycle: ThreadLifecycle) -> Self {
        Self {
            state: lifecycle.state(),
            presence: lifecycle.presence(),
            active_turn: match lifecycle {
                ThreadLifecycle::Running { active_turn }
                | ThreadLifecycle::NeedsInput { active_turn } => active_turn,
                _ => None,
            },
        }
    }
}
