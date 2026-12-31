//! Process-local ephemeral coordination state for company conversations:
//! refusal deduplication, active unfinished message tracking, in-memory outage
//! intervals and one-attempt notice markers, and per-message anomaly dedupe.
//!
//! All state here is intentionally ephemeral (`sdlc/policy/state-storage`) and
//! resets on runner restart.
use std::collections::{BTreeMap, HashSet};
use std::sync::{Mutex, PoisonError};

use instrukt_connector::{RefusalReason, Status};
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, SessionRef};
use instrukt_runner::state::RunnerState;
use jiff::Timestamp;
use tokio::sync::Notify;
use tokio::sync::futures::Notified;

use super::_availability::{NOTICE_AFTER, Notice, NoticeStep, Unfinished, curated_status};
use super::_store::{TurnKey, load_turn};
use super::_turn_status::{TurnStatusIdentity, read_turn_status};
use super::{ConversationError, LOG_TARGET};

type MessageKey = (ProjectSlug, String, String, String);
type SenderKey = (ProjectSlug, String, String, String);
type RefusalKey = (ProjectSlug, String, String, String, &'static str);

#[derive(Debug, Clone)]
struct ActiveMessage {
    sender: String,
    registration: Option<String>,
    reply_reference: Option<String>,
    admitted_at: Timestamp,
    unavailable_since: Option<Timestamp>,
    binding_conversation: Option<String>,
    session: Option<SessionRef>,
    input_id: Option<String>,
}

#[derive(Default)]
struct State {
    refusals: HashSet<RefusalKey>,
    unfinished: BTreeMap<MessageKey, ActiveMessage>,
    outage_notices: HashSet<SenderKey>,
    anomalies: HashSet<MessageKey>,
    voice_echoes: HashSet<MessageKey>,
}

impl State {
    fn retire_recovered_notices(&mut self, company: &ProjectSlug, connector: &str) {
        let still_out: HashSet<(String, String)> = self
            .unfinished
            .iter()
            .filter(|((c, k, _, _), msg)| {
                c == company && k == connector && msg.unavailable_since.is_some()
            })
            .map(|((_, _, conv, _), msg)| (conv.clone(), msg.sender.clone()))
            .collect();
        self.outage_notices.retain(|(c, k, conv, sender)| {
            !(c == company && k == connector) || still_out.contains(&(conv.clone(), sender.clone()))
        });
    }
}

/// Active turn identity attached to an unfinished message in [`EphemeralTracker`].
pub struct ActiveTurnRef<'a> {
    pub binding_conversation: &'a str,
    pub session: &'a SessionRef,
    pub input_id: Option<&'a str>,
}

/// Shared in-memory tracker coordinating `connector_host` workers
/// (`status_worker`, `notice_worker`) with `ConversationHandler`.
#[derive(Default)]
pub struct EphemeralTracker {
    state: Mutex<State>,
    changes: Notify,
}

impl EphemeralTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// The next admission or state transition after this call. A worker takes
    /// it before it reads the tracker, so a change during its pass wakes it.
    pub fn changed(&self) -> Notified<'_> {
        self.changes.notified()
    }

    /// Record a sender refusal if not already attempted in this runner lifetime.
    /// Returns `true` the first time so the caller performs one best-effort
    /// `Connector::turn_away`.
    pub fn claim_refusal(
        &self,
        company: &ProjectSlug,
        connector: &str,
        conversation: &str,
        sender: &str,
        reason: RefusalReason,
    ) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.refusals.insert((
            company.clone(),
            connector.to_owned(),
            conversation.to_owned(),
            sender.to_owned(),
            reason.as_str(),
        ))
    }

    /// Record an operator anomaly notification if not already raised for this
    /// message in this runner lifetime.
    pub fn claim_anomaly(
        &self,
        company: &ProjectSlug,
        connector: &str,
        conversation: &str,
        message: &str,
    ) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.anomalies.insert((
            company.clone(),
            connector.to_owned(),
            conversation.to_owned(),
            message.to_owned(),
        ))
    }

    /// Record a voice transcript echo attempt if not already attempted for
    /// this message in this runner lifetime (process-local complement to
    /// `conversation_turns.voice_echo_attempted_at`).
    pub fn claim_voice_echo(
        &self,
        company: &ProjectSlug,
        connector: &str,
        conversation: &str,
        message: &str,
    ) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.voice_echoes.insert((
            company.clone(),
            connector.to_owned(),
            conversation.to_owned(),
            message.to_owned(),
        ))
    }

    /// Register an admitted message in unfinished tracking, preserving any
    /// earlier `admitted_at` or open `unavailable_since` if already tracked.
    pub fn register_admitted(
        &self,
        company: &ProjectSlug,
        connector: &str,
        conversation: &str,
        message: &str,
        sender: &str,
        admitted_at: Timestamp,
    ) {
        self.register_admitted_with_context(
            &super::_store::TurnKey {
                company,
                connector,
                conversation,
                message,
            },
            sender,
            instrukt_connector::RequestContext::default(),
            admitted_at,
        );
    }

    /// Register an admitted message with optional verified push registration
    /// and reply reference so status and notice workers preserve the verified
    /// audience before dispatch.
    pub(super) fn register_admitted_with_context(
        &self,
        key: &super::_store::TurnKey<'_>,
        sender: &str,
        context: instrukt_connector::RequestContext<'_>,
        admitted_at: Timestamp,
    ) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let key = (
            key.company.clone(),
            key.connector.to_owned(),
            key.conversation.to_owned(),
            key.message.to_owned(),
        );
        let entry = state.unfinished.entry(key).or_insert(ActiveMessage {
            sender: sender.to_owned(),
            registration: context.registration.map(str::to_owned),
            reply_reference: context.reply_reference.map(str::to_owned),
            admitted_at,
            unavailable_since: None,
            binding_conversation: None,
            session: None,
            input_id: None,
        });
        if entry.registration.is_none() && context.registration.is_some() {
            entry.registration = context.registration.map(str::to_owned);
        }
        if entry.reply_reference.is_none() && context.reply_reference.is_some() {
            entry.reply_reference = context.reply_reference.map(str::to_owned);
        }
        drop(state);
        self.changes.notify_waiters();
    }

    /// Attach the active turn's identity (so `status_worker` can read curated
    /// updates from `state/company-turn-status/`) and close any open outage
    /// interval for this message.
    pub fn set_active_turn(
        &self,
        company: &ProjectSlug,
        connector: &str,
        conversation: &str,
        message: &str,
        turn: ActiveTurnRef<'_>,
    ) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let key = (
            company.clone(),
            connector.to_owned(),
            conversation.to_owned(),
            message.to_owned(),
        );
        if let Some(entry) = state.unfinished.get_mut(&key) {
            entry.binding_conversation = Some(turn.binding_conversation.to_owned());
            entry.session = Some(turn.session.clone());
            if let Some(id) = turn.input_id {
                entry.input_id = Some(id.to_owned());
            }
            entry.unavailable_since = None;
        }
        state.retire_recovered_notices(company, connector);
        drop(state);
        self.changes.notify_waiters();
    }

    /// Open the in-memory outage interval for an already-admitted message if
    /// not already open.
    pub fn mark_unavailable(
        &self,
        company: &ProjectSlug,
        connector: &str,
        conversation: &str,
        message: &str,
        at: Timestamp,
    ) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let key = (
            company.clone(),
            connector.to_owned(),
            conversation.to_owned(),
            message.to_owned(),
        );
        if let Some(entry) = state.unfinished.get_mut(&key) {
            entry
                .unavailable_since
                .get_or_insert(at.max(entry.admitted_at));
        }
        drop(state);
        self.changes.notify_waiters();
    }

    /// Clear the in-memory outage interval for one message and rearm the
    /// sender's notice if none of their remaining messages are unavailable.
    pub fn clear_unavailable(
        &self,
        company: &ProjectSlug,
        connector: &str,
        conversation: &str,
        message: &str,
    ) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let key = (
            company.clone(),
            connector.to_owned(),
            conversation.to_owned(),
            message.to_owned(),
        );
        if let Some(entry) = state.unfinished.get_mut(&key) {
            entry.unavailable_since = None;
        }
        state.retire_recovered_notices(company, connector);
        drop(state);
        self.changes.notify_waiters();
    }

    /// Remove a message once settled (answered, terminal error, or refused)
    /// and rearm the sender's outage notice when no outage remains.
    pub fn clear_message(
        &self,
        company: &ProjectSlug,
        connector: &str,
        conversation: &str,
        message: &str,
    ) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let key = (
            company.clone(),
            connector.to_owned(),
            conversation.to_owned(),
            message.to_owned(),
        );
        state.unfinished.remove(&key);
        state.retire_recovered_notices(company, connector);
        drop(state);
        self.changes.notify_waiters();
    }

    /// Snapshot unfinished admitted messages for `(company, connector)` with
    /// their current status line (`Unavailable`, curated `Update`, or `Working`).
    pub fn unfinished_for(
        &self,
        home: &Home,
        company: &ProjectSlug,
        connector: &str,
    ) -> Vec<Unfinished> {
        let snapshot: Vec<(String, String, ActiveMessage)> = {
            let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state
                .unfinished
                .iter()
                .filter(|((c, k, _, _), _)| c == company && k == connector)
                .map(|((_, _, conv, msg), entry)| (conv.clone(), msg.clone(), entry.clone()))
                .collect()
        };
        let mut invalid_records = 0;
        let mut read_failures = 0;
        // Check completion after sampling the text. An earlier read can miss
        // a reply posted before the update but still unseen by the tracker.
        let mut checked_progress = |conversation: &str, message: &str, text| {
            let key = TurnKey {
                company,
                connector,
                conversation,
                message,
            };
            match load_turn(&RunnerState::new(home), &key) {
                Ok(turn) => curated_status(text, turn.as_ref()),
                Err(error) => {
                    match error {
                        ConversationError::Refused(_) => invalid_records += 1,
                        _ => read_failures += 1,
                    }
                    None
                }
            }
        };
        let unfinished = snapshot
            .into_iter()
            .filter_map(|(conversation, message, entry)| {
                let status = if entry.unavailable_since.is_some() {
                    Status::Unavailable
                } else if let (Some(binding_conv), Some(session), Some(input_id)) = (
                    entry.binding_conversation.as_deref(),
                    entry.session.as_ref(),
                    entry.input_id.as_deref(),
                ) {
                    match read_turn_status(
                        home,
                        company.as_str(),
                        connector,
                        binding_conv,
                        &conversation,
                        &message,
                        TurnStatusIdentity { session, input_id },
                    ) {
                        Some(curated) => checked_progress(&conversation, &message, curated)?,
                        None => Status::Working,
                    }
                } else {
                    Status::Working
                };
                Some(Unfinished {
                    conversation,
                    message,
                    sender: entry.sender,
                    registration: entry.registration,
                    reply_reference: entry.reply_reference,
                    since: entry.unavailable_since,
                    status,
                })
            })
            .collect();
        if invalid_records > 0 || read_failures > 0 {
            tracing::warn!(
                target: LOG_TARGET,
                event = "company_turn_status_skipped",
                company = %company,
                connector,
                invalid_records,
                read_failures,
            );
        }
        unfinished
    }

    /// When the earliest notice no attempt was made for falls due on
    /// `(company, connector)`, past or future; `None` while none is owed.
    pub fn next_notice(&self, company: &ProjectSlug, connector: &str) -> Option<Timestamp> {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state
            .unfinished
            .iter()
            .filter(|((c, k, conv, _), entry)| {
                c == company
                    && k == connector
                    && !state.outage_notices.contains(&(
                        c.clone(),
                        k.clone(),
                        conv.clone(),
                        entry.sender.clone(),
                    ))
            })
            .filter_map(|(_, entry)| entry.unavailable_since)
            .min()
            .map(|since| since + NOTICE_AFTER)
    }

    /// Return overdue unavailable notices for `(company, connector)` after
    /// retiring markers whose sender has recovered.
    pub fn due_notices(
        &self,
        company: &ProjectSlug,
        connector: &str,
        now: Timestamp,
    ) -> Vec<Notice> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.retire_recovered_notices(company, connector);
        let mut due: BTreeMap<(String, String), (Option<String>, Option<String>)> = BTreeMap::new();
        for ((c, k, conv, _), entry) in &state.unfinished {
            if c == company
                && k == connector
                && entry
                    .unavailable_since
                    .is_some_and(|since| since + NOTICE_AFTER <= now)
            {
                due.entry((conv.clone(), entry.sender.clone()))
                    .or_insert_with(|| (entry.registration.clone(), entry.reply_reference.clone()));
            }
        }
        due.into_iter()
            .filter(|((conv, sender), _)| {
                !state.outage_notices.contains(&(
                    company.clone(),
                    connector.to_owned(),
                    conv.clone(),
                    sender.clone(),
                ))
            })
            .map(
                |((conversation, sender), (registration, reply_reference))| Notice {
                    conversation,
                    sender,
                    registration,
                    reply_reference,
                },
            )
            .collect()
    }

    /// Re-verify eligibility under lock and claim the one best-effort notice
    /// attempt for this outage before provider I/O.
    pub fn claim_notice(
        &self,
        company: &ProjectSlug,
        connector: &str,
        notice: &Notice,
        now: Timestamp,
    ) -> NoticeStep {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.retire_recovered_notices(company, connector);
        let overdue = state.unfinished.iter().any(|((c, k, conv, _), entry)| {
            c == company
                && k == connector
                && conv == &notice.conversation
                && entry.sender == notice.sender
                && entry
                    .unavailable_since
                    .is_some_and(|since| since + NOTICE_AFTER <= now)
        });
        if !overdue {
            return NoticeStep::Cancelled;
        }
        let inserted = state.outage_notices.insert((
            company.clone(),
            connector.to_owned(),
            notice.conversation.clone(),
            notice.sender.clone(),
        ));
        if inserted {
            NoticeStep::Post
        } else {
            NoticeStep::Cancelled
        }
    }
}
