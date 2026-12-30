//! What an edited message leads to: a turn, one fixed reply, or nothing.
use instrukt_connector::{Edit, Incoming};
use instrukt_runner::consumers::KeyedOutcome;
use instrukt_runner::state::{RunnerState, StateError};
use jiff::Timestamp;
use tokio::sync::watch;

use super::super::_store::{
    AttemptStatus, TurnKey, TurnRecord, record_edit_feedback, record_waiting_failure,
    settle_declined_edit, turn_may_be_pruned,
};
use super::super::_turns::{EDIT_AFTER_ACCEPTANCE, EDIT_NOT_LATEST};
use super::super::LOG_TARGET;
use super::{ConversationHandler, sleep_or_stop, wait_until};

/// What a delivery leads to, given the recorded turn of its message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Course {
    /// It is the version its turn carries, or a message with no turn yet.
    Deliver,
    /// It addresses the agent on a message with no turn: it may be taken up.
    Claim(Edit),
    /// It edits a message the agent received, and no edit was answered yet.
    Correct,
    /// Nothing is left to do.
    Done,
}

pub(super) fn course(edit: Option<Edit>, turn: Option<&TurnRecord>) -> Course {
    match (edit, turn) {
        (None, None) => Course::Deliver,
        (Some(edit), None) if edit.addressed => Course::Claim(edit),
        (Some(_), None) => Course::Done,
        (edit, Some(turn)) if turn.edited_at == edit.map(|edit| edit.at) => {
            if turn.attempt_status == AttemptStatus::Settled {
                Course::Done
            } else {
                Course::Deliver
            }
        }
        (Some(_), Some(turn)) if turn.edit_feedback_at.is_none() => Course::Correct,
        (_, Some(_)) => Course::Done,
    }
}

impl ConversationHandler {
    pub(super) fn nothing_left_to_do(
        &self,
        k: &TurnKey<'_>,
        incoming: &Incoming,
        turn: Option<&TurnRecord>,
    ) -> bool {
        let done = course(incoming.edit, turn) == Course::Done;
        // An edit of a message still waiting for its turn leaves that wait shown.
        if done && turn.is_some_and(|turn| turn.attempt_status == AttemptStatus::Settled) {
            self.clear_ephemeral(k);
        }
        done
    }

    pub(super) async fn reply_to_accepted_edit(
        &self,
        k: &TurnKey<'_>,
        incoming: &Incoming,
        shutdown: &mut watch::Receiver<bool>,
    ) -> KeyedOutcome {
        self.reply_to_edit(
            k,
            incoming,
            EDIT_AFTER_ACCEPTANCE,
            record_edit_feedback,
            shutdown,
        )
        .await
    }

    pub(super) async fn decline_edit(
        &self,
        k: &TurnKey<'_>,
        incoming: &Incoming,
        shutdown: &mut watch::Receiver<bool>,
    ) -> KeyedOutcome {
        self.reply_to_edit(k, incoming, EDIT_NOT_LATEST, settle_declined_edit, shutdown)
            .await
    }

    /// Post `text` once and `record` it. A wait the provider names is waited
    /// out; any other failed post is final.
    async fn reply_to_edit(
        &self,
        k: &TurnKey<'_>,
        incoming: &Incoming,
        text: &str,
        record: fn(&RunnerState, &TurnKey<'_>, Timestamp) -> Result<(), StateError>,
        shutdown: &mut watch::Receiver<bool>,
    ) -> KeyedOutcome {
        loop {
            let admitted = self.current.get();
            let validated = match self.validate_incoming(&admitted, k.company, incoming) {
                Ok(validated) => validated,
                Err(error) => {
                    return KeyedOutcome::DeadLetter {
                        failure: error.to_string(),
                    };
                }
            };
            let posted = match self.connectors.open(&admitted, k.company, k.connector) {
                Ok(connector) => {
                    connector
                        .turn_away(
                            &validated.provider_conversation,
                            text,
                            validated.request_context(),
                        )
                        .await
                }
                Err(error) => Err(error),
            };
            if let Err(error) = posted {
                tracing::warn!(target: LOG_TARGET, event = "conversation_edit_reply_failed", company = %k.company, connector = k.connector, conversation = k.conversation, message = k.message, %error);
                if error.wait.is_some() {
                    if sleep_or_stop(wait_until(error.wait.as_ref()), shutdown).await {
                        return KeyedOutcome::Interrupted;
                    }
                    continue;
                }
            }
            return match record(&RunnerState::new(&self.home), k, self.now()) {
                Ok(()) => KeyedOutcome::Ack,
                Err(error) => {
                    tracing::warn!(target: LOG_TARGET, event = "conversation_edit_reply_unrecorded", %error);
                    KeyedOutcome::Interrupted
                }
            };
        }
    }

    /// Whether the edited message can be taken up: it was the latest in its
    /// conversation, and no turn of it can have been pruned.
    pub(super) async fn latest_when_edited(
        &self,
        k: &TurnKey<'_>,
        incoming: &Incoming,
        edit: Edit,
        shutdown: &mut watch::Receiver<bool>,
    ) -> Result<bool, KeyedOutcome> {
        let state = RunnerState::new(&self.home);
        match turn_may_be_pruned(&state, k, incoming.channel.as_deref(), incoming.written_at) {
            Ok(false) => {}
            Ok(true) => return Ok(false),
            Err(error) => {
                tracing::warn!(target: LOG_TARGET, event = "conversation_turn_load_failed", %error);
                return Err(KeyedOutcome::Interrupted);
            }
        }
        loop {
            let admitted = self.current.get();
            let validated = self
                .validate_incoming(&admitted, k.company, incoming)
                .map_err(|error| KeyedOutcome::DeadLetter {
                    failure: error.to_string(),
                })?;
            let error = match self.connectors.open(&admitted, k.company, k.connector) {
                Ok(connector) => {
                    match connector
                        .latest_when_edited(
                            &validated.provider_conversation,
                            k.message,
                            edit.at,
                            validated.request_context(),
                        )
                        .await
                    {
                        Ok(latest) => return Ok(latest),
                        Err(error) if error.wait.is_none() => {
                            tracing::warn!(target: LOG_TARGET, event = "conversation_edit_latest_unestablished", company = %k.company, connector = k.connector, conversation = k.conversation, message = k.message, %error);
                            return Ok(false);
                        }
                        Err(error) => error,
                    }
                }
                Err(error) => error,
            };
            let _ = record_waiting_failure(
                &state,
                k,
                &incoming.sender,
                incoming.is_direct,
                &error.to_string(),
                self.now(),
            );
            if sleep_or_stop(wait_until(error.wait.as_ref()), shutdown).await {
                return Err(KeyedOutcome::Interrupted);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(at: &str) -> Edit {
        Edit {
            at: at.parse().unwrap(),
            addressed: true,
        }
    }

    /// A turn that carries `edit`.
    fn turn(edit: Edit, attempt_status: AttemptStatus) -> TurnRecord {
        TurnRecord {
            sender_name: None,
            sender_email: None,
            sender_is_admin: false,
            attempt_status,
            dispatch_command_id: None,
            observed_run_id: None,
            boundary: None,
            voice_echo_attempted_at: None,
            replied_at: None,
            edited_at: Some(edit.at),
            edit_feedback_at: None,
            channel: None,
            updated_at: edit.at,
        }
    }

    #[test]
    fn the_first_version_arriving_after_its_edit_was_taken_up_leads_to_nothing() {
        let taken_up = turn(edit("2026-12-10T12:05:00Z"), AttemptStatus::Dispatched);
        let feedback_made = TurnRecord {
            edit_feedback_at: Some(taken_up.updated_at),
            ..taken_up
        };
        assert_eq!(course(None, Some(&feedback_made)), Course::Done);
    }

    #[test]
    fn an_edit_delivered_again_goes_on_with_its_own_turn() {
        let taken_up = edit("2026-12-10T12:05:00Z");
        let turn = turn(taken_up, AttemptStatus::RetryPending);
        assert_eq!(course(Some(taken_up), Some(&turn)), Course::Deliver);
    }

    #[test]
    fn a_later_edit_of_an_edit_that_was_taken_up_is_corrected() {
        let turn = turn(edit("2026-12-10T12:05:00Z"), AttemptStatus::Settled);
        assert_eq!(
            course(Some(edit("2026-12-10T12:06:00Z")), Some(&turn)),
            Course::Correct
        );
    }
}
