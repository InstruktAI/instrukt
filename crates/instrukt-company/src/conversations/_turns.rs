//! Pure turn-lifecycle correlation helpers for live runtime projection state
//! (`active_turn` + bounded `recent_turns`).
use instrukt_core::ids::RunId;
use instrukt_runner::runtime::{ObservedTurn, OpeningInput, SessionState, Thread, TurnState};
use jiff::{SignedDuration, Timestamp};

use super::_store::TurnRecord;
use super::envelopes::{self, Span};

/// Grace period after send acceptance while a thread stays idle without
/// matching any active or recent turn before escalating (`UC-CV26`).
pub const UNOBSERVED_SENT_GRACE: SignedDuration = SignedDuration::from_mins(2);

/// Sanitized member-facing reply posted when bounded retries exhaust or a
/// confirmed addressed turn finishes idle without replying (`UC-CV26`).
pub const STANDARD_ERROR_REPLY: &str =
    "Sorry, I ran into a problem while handling your request. Please try again in a moment.";

/// Fixed reply posted when a non-member addresses a `members`-admitting connector.
pub const TURN_AWAY: &str = "I only answer members of this workspace.";

/// Fixed reply posted when a non-administrator addresses an `admins_only` connector.
pub const TURN_AWAY_NOT_ADMIN: &str = "I only answer workspace administrators.";

/// Fixed reply to an edit of a message the agent already received (`UC-CV37`).
pub const EDIT_AFTER_ACCEPTANCE: &str =
    "I've already received your original message. Please send any corrections as a new message.";

/// Fixed reply to an edit that newly addresses the agent on a message not
/// established as the latest in its conversation (`UC-CV38`).
pub const EDIT_NOT_LATEST: &str = "Please mention me in a new message so I can pick this up.";

/// Fixed unavailable notice sentence posted after the waiting person's provider mention.
pub const NOTICE: &str = "The assistant is temporarily unavailable. Your message is saved and you'll get the answer here when it's back — no need to send it again.";

/// Fixed calm working status text shown while the agent handles a request.
pub const WORKING: &str = "is working on your request";

/// Fixed status text shown while the assistant cannot work on a saved message.
pub const UNAVAILABLE: &str = "is temporarily unavailable — your message is saved";

pub(super) const FAILED_TURN_CAUSE: &str = "the turn ended without a reply";
pub(super) const IDLE_WITHOUT_REPLY_CAUSE: &str = "the turn finished idle without replying";
pub(super) const RETRY_EXHAUSTED_CAUSE: &str = "failed-turn retries exhausted without a reply";
pub(super) const EVICTED_WITHOUT_REPLY_CAUSE: &str =
    "the delivered turn completed outside the recent turn window without replying";
pub(super) const UNOBSERVED_GRACE_EXPIRED_CAUSE: &str =
    "the delivered turn was never observed running before the idle grace deadline";

/// Projection window size beyond which a full `recent_turns` window whose
/// oldest timestamp postdates `attempt_started` proves eviction.
const RECENT_TURNS_WINDOW_CAP: usize = 10;

/// What a single `RuntimeAdapter::read_state` observation shows for a
/// dispatched addressed turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TurnObservation {
    /// Turn is actively running on the thread; keep holding the binding key
    /// slot even if an explicit reply already posted mid-turn.
    Active { run_id: RunId },
    /// Turn has not started yet (preparing/queued/idle within grace window).
    PreStart,
    /// Turn finished normally (`TurnState::Completed`).
    Completed,
    /// Turn ended in failure (`TurnState::Failed` or `SessionState::EndedFailed`).
    Failed,
    /// Turn was observed running earlier or evicted from the recent-turns window.
    Evicted,
    /// Thread remained idle past `UNOBSERVED_SENT_GRACE` without observing the turn.
    UnobservedGraceExpired,
}

fn input_matches_boundary(opening: &OpeningInput, boundary: Option<&str>) -> bool {
    let (OpeningInput::Text(text), Some(boundary)) = (opening, boundary) else {
        return false;
    };
    envelopes::segment(text.as_str())
        .into_iter()
        .any(|span| matches!(span, Span::Member { boundary: found, .. } if found == boundary))
}

/// The input whose work `turn` is: what began the run it was last seen as,
/// or what was dispatched for it.
fn origin<'a>(turn: &'a TurnRecord, recent: &'a [ObservedTurn]) -> Option<&'a str> {
    turn.observed_run_id
        .as_deref()
        .and_then(|run| {
            recent
                .iter()
                .find(|observed| observed.run_id.as_str() == run)
        })
        .and_then(ObservedTurn::origin)
        .map(|input| input.as_str())
        .or(turn.dispatch_command_id.as_deref())
}

pub(super) fn matches_active(turn: &TurnRecord, thread: &Thread) -> bool {
    let Some(active) = thread.active_turn() else {
        return false;
    };
    if let Some(expected) = turn.observed_run_id.as_deref()
        && expected == active.run_id.as_str()
    {
        return true;
    }
    if let (Some(expected), Some(actual)) = (
        origin(turn, &thread.recent_turns),
        active.origin().map(|id| id.as_str()),
    ) && expected == actual
    {
        return true;
    }
    input_matches_boundary(&active.opening_input, turn.boundary.as_deref())
}

/// The latest run that did the work of `turn`: a continuation stands for the
/// runs it goes on from.
pub(super) fn find_recent_turn<'a>(
    turn: &TurnRecord,
    recent: &'a [ObservedTurn],
) -> Option<&'a ObservedTurn> {
    let origin = origin(turn, recent);
    recent
        .iter()
        .rev()
        .find(|observed| {
            origin.is_some() && observed.origin().map(|input| input.as_str()) == origin
        })
        .or_else(|| {
            recent
                .iter()
                .rev()
                .find(|observed| turn.observed_run_id.as_deref() == Some(observed.run_id.as_str()))
        })
}

fn oldest_recent_turn_time(recent: &[ObservedTurn]) -> Option<Timestamp> {
    recent
        .iter()
        .filter_map(|turn| match turn.state {
            TurnState::Active { started_at } => Some(started_at),
            TurnState::Completed { started_at, .. } => Some(started_at),
            TurnState::Failed {
                started_at,
                completed_at,
            } => Some(started_at.unwrap_or(completed_at)),
            TurnState::Preparing | TurnState::Queued => None,
        })
        .min()
}

/// Classify the live state of one dispatched `TurnRecord` against `thread`.
pub(super) fn classify_turn(
    turn: &TurnRecord,
    thread: &Thread,
    now: Timestamp,
    attempt_started: Timestamp,
) -> TurnObservation {
    if let Some(active) = thread.active_turn()
        && matches_active(turn, thread)
    {
        return TurnObservation::Active {
            run_id: active.run_id.clone(),
        };
    }

    if let Some(recent) = find_recent_turn(turn, &thread.recent_turns) {
        return match recent.state {
            TurnState::Preparing | TurnState::Queued => TurnObservation::PreStart,
            TurnState::Active { .. } => TurnObservation::Active {
                run_id: recent.run_id.clone(),
            },
            TurnState::Completed { .. } => TurnObservation::Completed,
            TurnState::Failed { .. } => TurnObservation::Failed,
        };
    }

    let is_idle = thread.active_turn().is_none()
        && matches!(
            thread.state(),
            SessionState::Waiting | SessionState::InputReady | SessionState::EndedFailed
        );

    // If an explicit reply was already posted and the thread is idle (or the
    // turn was previously observed), treat it as completed so settlement exits.
    if turn.replied_at.is_some() && (is_idle || turn.observed_run_id.is_some()) {
        return TurnObservation::Completed;
    }

    let was_observed = turn.observed_run_id.is_some();
    let window_full = thread.recent_turns.len() >= RECENT_TURNS_WINDOW_CAP;
    let oldest_recent = oldest_recent_turn_time(&thread.recent_turns);
    let window_evicted =
        window_full && oldest_recent.is_some_and(|oldest| oldest > attempt_started);
    let grace_expired = is_idle && now >= attempt_started + UNOBSERVED_SENT_GRACE;

    if was_observed || window_evicted || grace_expired {
        if thread.state() == SessionState::EndedFailed {
            TurnObservation::Failed
        } else if was_observed || window_evicted {
            TurnObservation::Evicted
        } else {
            TurnObservation::UnobservedGraceExpired
        }
    } else {
        TurnObservation::PreStart
    }
}
