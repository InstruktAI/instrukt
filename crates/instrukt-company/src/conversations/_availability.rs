//! Unfinished work, working status, and in-memory unavailable notice intervals.
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use jiff::Timestamp;

use super::_ephemeral::EphemeralTracker;

/// When a message's no-work interval opened, clamped at the message's admission.
/// `None` while no confirmed failure keeps the agent from working on it.
pub fn effective_since(
    own: Option<Timestamp>,
    admitted: Timestamp,
    shared: Option<Timestamp>,
) -> Option<Timestamp> {
    let shared = shared.map(|since| since.max(admitted));
    match (own, shared) {
        (Some(own), Some(shared)) => Some(own.min(shared)),
        (own, shared) => own.or(shared),
    }
}

/// An unfinished admitted message, and what its status shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unfinished {
    pub conversation: String,
    pub message: String,
    /// Its sender, the provider identity.
    pub sender: String,
    /// When its outage interval opened, while it is open.
    pub since: Option<Timestamp>,
    pub status: instrukt_connector::Status,
}

/// How long a person's outage interval lasts before they are owed the one
/// best-effort notice that the assistant is temporarily unavailable.
pub const NOTICE_AFTER: jiff::SignedDuration = jiff::SignedDuration::from_mins(1);

/// The longest a connector's notice worker waits before re-evaluating notice
/// eligibility in memory.
pub const INTAKE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);

/// One person's eligible unavailable notice in a conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub conversation: String,
    pub sender: String,
}

/// The in-memory one-attempt decision for an unavailable notice.
#[derive(Debug, PartialEq, Eq)]
pub enum NoticeStep {
    Cancelled,
    Post,
}

/// Snapshot unfinished admitted messages for `(company, connector)` from
/// `tracker` and lock-free `state/company-turn-status/` files.
pub fn unfinished(
    tracker: &EphemeralTracker,
    home: &Home,
    company: &ProjectSlug,
    connector: &str,
) -> Vec<Unfinished> {
    tracker.unfinished_for(home, company, connector)
}

/// Find due notices in memory, retiring attempt markers whose interval recovered.
pub fn notices(
    tracker: &EphemeralTracker,
    company: &ProjectSlug,
    connector: &str,
    now: Timestamp,
) -> Vec<Notice> {
    tracker.due_notices(company, connector, now)
}

/// Recheck the person's interval and claim the one attempt before provider I/O.
pub fn notice_step(
    tracker: &EphemeralTracker,
    company: &ProjectSlug,
    connector: &str,
    notice: &Notice,
    now: Timestamp,
) -> NoticeStep {
    tracker.claim_notice(company, connector, notice, now)
}
