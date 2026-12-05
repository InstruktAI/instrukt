//! Run the conversation relay: reconcile live turns, post terminal error
//! replies directly through connectors, and deliver queued addressed messages.
use instrukt_core::config::Admitted;
use instrukt_core::home::Home;
use instrukt_core::ids::SessionRef;
use instrukt_core::state_db::rusqlite::params;
use instrukt_runner::interfaces::CompanyRelayPass;
use instrukt_runner::keyed;
use instrukt_runner::runtime::{Presence, RuntimeAdapter, SessionState};
use instrukt_runner::sessions::SessionsError;
use instrukt_runner::state::{self, RunnerState, StateError};
use jiff::Timestamp;
use std::sync::Arc;

use super::_availability::{retire_notices, unavailable};
use super::_delivery::{
    accepted, adopt_replacement, clear_rejected_send, next_message, record_delivery_failure,
    schedule_earlier_failures, send_reconciliation_due, send_unknown, stale_acknowledgement,
};
use super::_outbound::post_direct_pieces;
use super::_store::{
    Conversation, Message, Stage, clear_idle_answer_failures, conversations, lock, open_messages,
    prune_superseded_failures, relay_stages, relay_work_filter, reread, set_failure,
    set_message_failure,
};
use super::_turns::{STANDARD_ERROR_REPLY, reconcile_thread, settle_terminal_error};
use super::{ConversationError, LOG_TARGET};
use _workers::{CheckArgs, CheckedDelivery, DeliveryCheck, DispatchArgs, PolledState};

mod _workers;

pub use _workers::ANSWER_OPERATOR_BOUND;
pub(super) use _workers::RelayWorkers;

/// Split `text` into parts of at most `limit` characters, changing nothing
/// in it. While more than `limit` characters remain, a part takes the first
/// `limit` of them and ends after the last line break among them when that
/// line break lies after the first half, and after the `limit`th character
/// otherwise. The remainder is the last part, unchanged; an empty text has
/// no part.
pub fn split(text: &str, limit: usize) -> Vec<String> {
    let mut parts = Vec::new();
    let mut rest = text;
    while rest.chars().count() > limit {
        let mut end = 0;
        let mut after_break = None;
        for (index, (at, character)) in rest.char_indices().take(limit).enumerate() {
            end = at + character.len_utf8();
            if character == '\n' && index >= limit / 2 {
                after_break = Some(end);
            }
        }
        let at = after_break.unwrap_or(end);
        parts.push(rest[..at].to_owned());
        rest = &rest[at..];
    }
    if !rest.is_empty() {
        parts.push(rest.to_owned());
    }
    parts
}

/// A later settled turn (excluding terminal-error rows) supersedes earlier failures of the same sender.
pub(super) fn settle_failed_messages(
    tx: &instrukt_core::state_db::rusqlite::Transaction<'_>,
    company: &str,
    connector: &str,
    conversation: &str,
    now: Timestamp,
) -> Result<(), StateError> {
    tx.execute(
        "UPDATE conversation_messages AS failed
         SET superseded_at=?4,unavailable_since=NULL,retry_at=NULL
         WHERE failed.company=?1 AND failed.connector=?2 AND failed.conversation=?3
           AND failed.state='failed' AND failed.superseded_at IS NULL AND failed.send_unknown_at IS NULL
           AND EXISTS(SELECT 1 FROM conversation_messages
             WHERE company=failed.company AND connector=failed.connector
               AND conversation=failed.conversation AND sender=failed.sender
               AND admission_position>failed.admission_position
               AND state='answered' AND turn IS NOT NULL
               AND terminal_error_queued_at IS NULL)",
        params![company, connector, conversation, format!("{now:.9}")],
    )
    .map_err(state::sql(&state::db_path(tx)))?;
    retire_notices(tx, company, connector, conversation)?;
    Ok(())
}

fn blocked(
    home: &Home,
    adapter: &dyn RuntimeAdapter,
    state: &RunnerState,
    c: &Conversation,
    session: &SessionRef,
    presence: Option<Presence>,
    now: Timestamp,
) -> Result<(), ConversationError> {
    let finding = match presence {
        Some(presence) => {
            keyed::presence_finding(home, adapter, &c.semantic_key, session, presence)?
        }
        None => None,
    };
    let failure = finding.map_or_else(
        || {
            format!(
                "the runtime cannot establish presence for thread {session} under `{}`",
                c.semantic_key
            )
        },
        |finding| finding.to_string(),
    );
    set_failure(state, c, Some(&failure))?;
    let waiting = open_messages(state, c)?
        .into_iter()
        .map(|message| (message.conversation, message.message))
        .collect::<Vec<_>>();
    unavailable(state, c, &waiting, now)?;
    Ok(())
}

/// One pass of the company conversation relay:
/// 1. Prune expired superseded failures and context receipts.
/// 2. Poll live thread state off-loop via `RelayWorkers::poll_state`, reconcile
///    in-flight turns, post any terminal error replies directly through the
///    connector before settling them locally, trigger demand-driven rollover
///    for pre-upgrade sessions, and deliver the next queued addressed message.
/// 3. Clear idle conversation failures and any prior `conversation_relay.failure`
///    record once the full pass succeeds.
pub(super) fn relay(
    home: &Home,
    admitted: &Admitted,
    adapter: Arc<dyn RuntimeAdapter>,
    workers: &RelayWorkers,
    pass: CompanyRelayPass,
) -> Result<(), ConversationError> {
    let state = RunnerState::new(home);
    let connectors = workers.connectors.as_ref();
    let clock = || connectors.now();
    prune_superseded_failures(&state, clock())?;

    let work = match pass {
        CompanyRelayPass::CatchUp => conversations(&state, "", [])?,
        CompanyRelayPass::Retry => conversations(
            &state,
            &format!("WHERE {}", relay_work_filter()),
            relay_stages(),
        )?,
    };
    for initial in work {
        if !connectors.ready(admitted, &initial.company, &initial.connector) {
            continue;
        }
        if workers.is_dispatching(&initial) {
            // The delivery owns the conversation record until it returns.
            continue;
        }
        let _lock = match lock(home, &initial) {
            Ok(lock) => lock,
            Err(error) => {
                tracing::warn!(target: LOG_TARGET, event = "conversation_lock_unavailable", company = %initial.company, connector = %initial.connector, key = %initial.semantic_key, error = %error);
                let waited = open_messages(&state, &initial)?
                    .into_iter()
                    .filter(|m| matches!(m.stage, Stage::Pending | Stage::Sent))
                    .map(|m| (m.conversation, m.message))
                    .collect::<Vec<_>>();
                unavailable(&state, &initial, &waited, connectors.now())?;
                continue;
            }
        };
        let Some(mut c) = reread(&state, &initial)? else {
            continue;
        };

        let before_read = open_messages(&state, &c)?;
        if before_read.iter().any(|message| {
            message.stage == Stage::Failed
                && !message.send_unknown
                && message.retry_at.is_none()
                && message.boundary.is_some()
                && message.terminal_error_queued_at.is_none()
        }) {
            schedule_earlier_failures(&state, &c, clock())?;
        }

        let original_binding = c.session.clone();
        let replacement = if before_read.is_empty() {
            None
        } else {
            adopt_replacement(home, &state, adapter.as_ref(), &mut c)?
        };
        if replacement.is_some() || c.session != original_binding {
            if let CheckedDelivery::Checked {
                candidate,
                result: Ok(DeliveryCheck::Accepted),
            } = workers.poll(&c)
            {
                stale_acknowledgement(&c, &candidate.message);
            }
            workers.invalidate_check(&c);
            workers.invalidate_state_read(&c);
            if replacement.is_some() {
                workers.succeed(home, admitted, Arc::clone(&adapter), c.clone());
            }
            continue;
        }

        if let Some(session) = c.session.clone() {
            if before_read.is_empty() && !workers.is_checking(&c) {
                let _ = workers.poll(&c);
                continue;
            }
            let is_checking = workers.is_checking(&c);
            let needs_turn_poll = before_read.iter().any(|m| {
                m.stage == Stage::Sent
                    || (m.send_unknown && matches!(m.stage, Stage::Pending | Stage::Failed))
                    || (is_checking
                        && m.attempted.is_some()
                        && matches!(m.stage, Stage::Pending | Stage::Failed))
            }) || c.needs_explicit_rollover;
            let polled_thread = if needs_turn_poll {
                match workers.poll_state(Arc::clone(&adapter), &c, &session) {
                    PolledState::Pending => continue,
                    PolledState::Ready(result) => match *result {
                        Ok(thread) => Some(thread),
                        Err(error) => {
                            let cause = adapter
                                .diagnostic("conversation turn observation", &error)
                                .to_string();
                            tracing::warn!(target: LOG_TARGET, event = "conversation_turn_unobserved", company = %c.company, connector = %c.connector, key = %c.semantic_key, error = %cause);
                            set_failure(&state, &c, Some(&cause))?;
                            let open = open_messages(&state, &c)?;
                            let sent = open
                                .iter()
                                .filter(|m| m.stage == Stage::Sent)
                                .map(|m| (m.conversation.clone(), m.message.clone()))
                                .collect::<Vec<_>>();
                            let now = clock();
                            unavailable(&state, &c, &sent, now)?;
                            for message in open.iter().filter(|m| send_reconciliation_due(m, now)) {
                                send_unknown(&state, &c, message, now, &cause)?;
                            }
                            workers.report_answer_failure(admitted, &state, &c, true, now)?;
                            continue;
                        }
                    },
                }
            } else {
                None
            };

            let check = match workers.poll(&c) {
                CheckedDelivery::Checked {
                    candidate,
                    result: Ok(DeliveryCheck::Accepted),
                } => {
                    if candidate.invalidated || c.session.as_ref() != Some(&candidate.session) {
                        stale_acknowledgement(&c, &candidate.message);
                    } else if accepted(
                        &state,
                        &c,
                        &candidate.conversation,
                        &candidate.message,
                        candidate.boundary.as_deref(),
                        None,
                        None,
                    )? {
                        continue;
                    }
                    CheckedDelivery::Idle
                }
                other => other,
            };

            if let Some(ref thread) = polled_thread {
                let observed = thread.presence();
                if observed == Presence::Present {
                    set_failure(&state, &c, None)?;
                } else {
                    if !open_messages(&state, &c)?.is_empty() {
                        if matches!(observed, Presence::Archived | Presence::Absent) {
                            workers.succeed(home, admitted, Arc::clone(&adapter), c.clone());
                        } else {
                            blocked(
                                home,
                                adapter.as_ref(),
                                &state,
                                &c,
                                &session,
                                Some(observed),
                                clock(),
                            )?;
                        }
                    }
                    continue;
                }

                let outcome = reconcile_thread(&state, &c, thread, clock())?;
                for terminal in &outcome.terminal_errors {
                    let post_result = connectors
                        .open(admitted, &c.company, &c.connector)
                        .map_err(ConversationError::from)
                        .and_then(|connector| {
                            let parts =
                                split(STANDARD_ERROR_REPLY, connector.limits().message_chars);
                            let receipts = post_direct_pieces(
                                connector.as_ref(),
                                &terminal.conversation,
                                &parts,
                                clock(),
                            )?;
                            Ok((parts, receipts))
                        });
                    match post_result {
                        Ok((parts, receipts)) => {
                            if settle_terminal_error(
                                &state,
                                &c,
                                terminal,
                                &parts,
                                &receipts,
                                clock(),
                            )? {
                                workers.report_message_anomaly(
                                    admitted,
                                    &c,
                                    &terminal.conversation,
                                    &terminal.message,
                                );
                            }
                        }
                        Err(error) => {
                            tracing::warn!(
                                target: LOG_TARGET,
                                event = "conversation_error_reply_failed",
                                company = %c.company,
                                connector = %c.connector,
                                key = %c.semantic_key,
                                conversation = %terminal.conversation,
                                message = %terminal.message,
                                %error,
                            );
                            set_message_failure(
                                &state,
                                &c,
                                &terminal.conversation,
                                &terminal.message,
                                Some(&error.to_string()),
                            )?;
                            unavailable(
                                &state,
                                &c,
                                &[(terminal.conversation.clone(), terminal.message.clone())],
                                clock(),
                            )?;
                        }
                    }
                }
            }

            let open_after = open_messages(&state, &c)?;
            if open_after
                .iter()
                .any(|m| m.stage == Stage::Failed && m.failed_turns > 0)
            {
                workers.report_answer_failure(admitted, &state, &c, false, clock())?;
            }

            // Demand-driven one-time rollover for pre-upgrade turn_output bindings.
            if let Some(ref thread) = polled_thread
                && c.needs_explicit_rollover
                && !open_after.is_empty()
            {
                let is_idle = thread.active_turn().is_none()
                    && matches!(
                        thread.state(),
                        SessionState::InputReady | SessionState::EndedFailed
                    );
                if is_idle {
                    workers.rollover(home, admitted, Arc::clone(&adapter), c.clone());
                }
                continue;
            }

            let check = match check {
                CheckedDelivery::Checked { candidate, result }
                    if c.session.as_ref() == Some(&candidate.session) =>
                {
                    if candidate.invalidated {
                        None
                    } else if let Ok(DeliveryCheck::Presence(presence)) = result
                        && presence != Presence::Present
                    {
                        if matches!(presence, Presence::Archived | Presence::Absent) {
                            workers.succeed(home, admitted, Arc::clone(&adapter), c.clone());
                        } else {
                            blocked(
                                home,
                                adapter.as_ref(),
                                &state,
                                &c,
                                &candidate.session,
                                Some(presence),
                                clock(),
                            )?;
                        }
                        continue;
                    } else {
                        Some((candidate, result))
                    }
                }
                CheckedDelivery::Checking(candidate) => {
                    if !candidate.invalidated && c.session.as_ref() == Some(&candidate.session) {
                        let now = clock();
                        if let Some(message) = open_after.iter().find(|message| {
                            message.conversation == candidate.conversation
                                && message.message == candidate.message
                                && message.boundary == candidate.boundary
                                && message.attempted == candidate.attempted
                                && send_reconciliation_due(message, now)
                        }) {
                            send_unknown(
                                &state,
                                &c,
                                message,
                                now,
                                "the runtime did not finish reading the input",
                            )?;
                        }
                    }
                    continue;
                }
                CheckedDelivery::DispatchFailed => continue,
                CheckedDelivery::Misplaced => {
                    if !open_after.is_empty() {
                        workers.succeed(home, admitted, Arc::clone(&adapter), c.clone());
                    }
                    continue;
                }
                _ => None,
            };

            let mut checked_head: Option<(String, String)> = None;
            if let Some((candidate, result)) = check
                && let Some(next) = open_after.iter().find(|message| {
                    matches!(message.stage, Stage::Pending | Stage::Failed)
                        && !message.send_unknown
                        && message.conversation == candidate.conversation
                        && message.message == candidate.message
                        && message.boundary == candidate.boundary
                        && message.attempted == candidate.attempted
                })
            {
                match result {
                    Ok(DeliveryCheck::Ready) => {
                        checked_head = candidate.head_conversation.zip(candidate.head);
                    }
                    Ok(DeliveryCheck::RejectedSend) => {
                        if let Some(boundary) = next.boundary.as_deref() {
                            clear_rejected_send(
                                &state,
                                &c,
                                &next.conversation,
                                &next.message,
                                boundary,
                            )?;
                        }
                        continue;
                    }
                    Ok(DeliveryCheck::RetrySend) => {
                        if next_message(&open_after, &c, clock()).is_some_and(|head| {
                            head.conversation == next.conversation && head.message == next.message
                        }) {
                            workers.dispatch(DispatchArgs {
                                home,
                                admitted,
                                adapter: Arc::clone(&adapter),
                                c,
                                conversation: next.conversation.clone(),
                                message: next.message.clone(),
                            });
                        }
                        continue;
                    }
                    Ok(DeliveryCheck::UnconfirmedSend)
                        if send_reconciliation_due(next, clock()) =>
                    {
                        send_unknown(
                            &state,
                            &c,
                            next,
                            clock(),
                            "the runtime has other work or cannot confirm this input",
                        )?;
                        continue;
                    }
                    Ok(_) => continue,
                    Err(error)
                        if matches!(
                            *error,
                            SessionsError::ThreadMisplaced { idle: true, .. }
                                | SessionsError::Runtime(
                                    instrukt_runner::runtime::RuntimeError::ThreadMisplaced {
                                        idle: true,
                                        ..
                                    }
                                )
                        ) =>
                    {
                        if !open_after.is_empty() {
                            workers.succeed(home, admitted, Arc::clone(&adapter), c.clone());
                        }
                        continue;
                    }
                    Err(error)
                        if matches!(
                            *error,
                            SessionsError::ThreadMisplaced { idle: false, .. }
                                | SessionsError::Runtime(
                                    instrukt_runner::runtime::RuntimeError::ThreadMisplaced {
                                        idle: false,
                                        ..
                                    }
                                )
                        ) =>
                    {
                        let cause = match &*error {
                            SessionsError::Runtime(native) => adapter
                                .diagnostic("conversation delivery", native)
                                .to_string(),
                            other => other.to_string(),
                        };
                        tracing::warn!(target: LOG_TARGET, event = "conversation_delivery_failed", company = %c.company, connector = %c.connector, key = %c.semantic_key, error = %cause);
                        set_message_failure(
                            &state,
                            &c,
                            &next.conversation,
                            &next.message,
                            Some(&cause),
                        )?;
                        continue;
                    }
                    Err(error) => {
                        if send_reconciliation_due(next, clock()) {
                            let cause = match &*error {
                                SessionsError::Runtime(native) => adapter
                                    .diagnostic("conversation delivery", native)
                                    .to_string(),
                                other => other.to_string(),
                            };
                            send_unknown(&state, &c, next, clock(), &cause)?;
                            continue;
                        }
                        record_delivery_failure(
                            adapter.as_ref(),
                            &state,
                            &c,
                            next,
                            &clock,
                            &Err((*error).into()),
                        )?;
                        continue;
                    }
                }
            }

            let open = open_messages(&state, &c)?;
            let was_before = |candidate: &Message| {
                before_read.iter().any(|message| {
                    matches!(message.stage, Stage::Pending | Stage::Failed)
                        && message.conversation == candidate.conversation
                        && message.message == candidate.message
                })
            };
            let next = next_message(&open, &c, clock()).filter(|candidate| was_before(candidate));

            // Accept any lost acknowledgment before trying to serve a
            // different queue head that arrived meanwhile.
            let unconfirmed_send = open.iter().find(|m| {
                matches!(m.stage, Stage::Pending | Stage::Failed)
                    && m.attempted.is_some()
                    && !m.send_unknown
                    && was_before(m)
            });
            if let Some(candidate) = unconfirmed_send {
                workers.check(CheckArgs {
                    adapter: Arc::clone(&adapter),
                    c: &c,
                    session: &session,
                    next: candidate,
                    head: next,
                    checkout: home.company_dir(&c.company),
                });
                continue;
            }
            let next_id = next.map(|m| (m.conversation.as_str(), m.message.as_str()));
            let checked_id = checked_head
                .as_ref()
                .map(|(conv, msg)| (conv.as_str(), msg.as_str()));
            if next_id != checked_id || checked_head.is_none() {
                if let Some(candidate) = next {
                    workers.check(CheckArgs {
                        adapter: Arc::clone(&adapter),
                        c: &c,
                        session: &session,
                        next: candidate,
                        head: next,
                        checkout: home.company_dir(&c.company),
                    });
                }
                continue;
            }
            if let Some(next) = next {
                workers.dispatch(DispatchArgs {
                    home,
                    admitted,
                    adapter: Arc::clone(&adapter),
                    c,
                    conversation: next.conversation.clone(),
                    message: next.message.clone(),
                });
            }
        } else {
            if matches!(workers.poll(&c), CheckedDelivery::DispatchFailed) {
                continue;
            }
            let open = open_messages(&state, &c)?;
            let next = next_message(&open, &c, clock()).filter(|candidate| {
                before_read.iter().any(|message| {
                    matches!(message.stage, Stage::Pending | Stage::Failed)
                        && message.conversation == candidate.conversation
                        && message.message == candidate.message
                })
            });
            if let Some(next) = next {
                workers.dispatch(DispatchArgs {
                    home,
                    admitted,
                    adapter: Arc::clone(&adapter),
                    c,
                    conversation: next.conversation.clone(),
                    message: next.message.clone(),
                });
            }
        }
    }
    clear_idle_answer_failures(&state)?;
    let had_relay_failure = state
        .read(|conn, path| {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM conversation_relay WHERE id=1 AND failure IS NOT NULL)",
                [],
                |row| row.get::<_, bool>(0),
            )
            .map_err(state::sql(path))
        })?
        .unwrap_or(false);
    if had_relay_failure {
        relay_state(home, None, clock());
    }
    Ok(())
}

/// Record at `now` whether the conversation relay runs: the cause of its
/// failure to start or of its end, kept until it runs again, with the start of
/// that failure kept across its retries.
pub fn relay_state(home: &Home, failure: Option<&str>, now: Timestamp) {
    let result = RunnerState::new(home).write::<_, StateError>(|tx| {
        tx.execute(
            "INSERT INTO conversation_relay(id,failure,updated_at) VALUES (1,?1,?2) ON CONFLICT(id) DO UPDATE SET failure=excluded.failure,updated_at=CASE WHEN excluded.failure IS NOT NULL AND conversation_relay.failure IS NOT NULL THEN conversation_relay.updated_at ELSE excluded.updated_at END",
            params![failure, now.to_string()],
        )
        .map_err(state::sql(&state::db_path(tx)))?;
        if failure.is_none() {
            let addresses = {
                let mut query = tx
                    .prepare("SELECT DISTINCT company,connector,conversation FROM conversation_refusals WHERE reason='unavailable'")
                    .map_err(state::sql(&state::db_path(tx)))?;
                query
                    .query_map([], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                        ))
                    })
                    .map_err(state::sql(&state::db_path(tx)))?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(state::sql(&state::db_path(tx)))?
            };
            for (company, connector, conversation) in addresses {
                retire_notices(tx, &company, &connector, &conversation)?;
            }
        }
        Ok(())
    });
    if let Err(error) = result {
        tracing::error!(target: LOG_TARGET, event = "conversation_relay_state_unrecorded", error = %error);
    }
}
