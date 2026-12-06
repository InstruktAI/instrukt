//! Retained NATS consumer delivering session-addressed author-decision events
//! into `runtime_inputs` (`kind: event`) without calling any runtime adapter
//! (`project/instrukt/spec/feature/runner/pull-request-review`).

use std::sync::Arc;

use instrukt_core::ids::SessionRef;
use jiff::Timestamp;
use serde_json::{Value, json};

use super::{Consumer, Interest, ReactionError};
use crate::events::{EventEnvelope, HomeKind, ReferenceKind, TypePattern};
use crate::inputs::{self, Entry, InputKind, Intent};
use crate::state::{RunnerState, StateError};
use crate::transport::EventScope;

pub(crate) const REVIEW_DELIVERY_CONSUMER: &str = "review-delivery";

fn failure(stage: &str, error: &dyn std::fmt::Display) -> ReactionError {
    ReactionError {
        stage: stage.into(),
        detail: error.to_string(),
    }
}

pub(crate) fn consumer(
    state: &RunnerState,
    wakeup: tokio::sync::mpsc::Sender<()>,
) -> Result<Consumer, crate::events::TypePatternError> {
    let state = state.clone();
    Ok(Consumer {
        name: REVIEW_DELIVERY_CONSUMER.into(),
        interest: Interest {
            patterns: vec![TypePattern::parse("runner.review_decision_needed")?],
            own_computer_only: true,
            external_on_reacting: false,
            subject_kinds: vec![ReferenceKind::Commit],
            home_kinds: vec![HomeKind::Project],
        },
        scopes: vec![EventScope::Local],
        reaction: Arc::new(move |event, now| react(&state, &wakeup, event, now)),
    })
}

fn react(
    state: &RunnerState,
    wakeup: &tokio::sync::mpsc::Sender<()>,
    event: &EventEnvelope,
    now: Timestamp,
) -> Result<Value, ReactionError> {
    match event.event_type.as_str() {
        "runner.review_decision_needed" => {
            deliver_review_decision_needed(state, wakeup, event, now)
        }
        other => Ok(json!({"ignored": other})),
    }
}

fn deliver_review_decision_needed(
    state: &RunnerState,
    wakeup: &tokio::sync::mpsc::Sender<()>,
    event: &EventEnvelope,
    now: Timestamp,
) -> Result<Value, ReactionError> {
    let project = required_str(event, "project", "review-decision-needed")?;
    let candidate = required_str(event, "candidate", "review-decision-needed")?;
    let commit = required_str(event, "commit", "review-decision-needed")?;
    let session_text = required_str(event, "session", "review-decision-needed")?;
    let target = SessionRef::parse(session_text)
        .map_err(|error| failure("review-decision-needed", &error))?;
    let envelope = event
        .encode()
        .map_err(|error| failure("review-decision-needed", &error))?;
    let source_at = event.time.timestamp().to_string();
    let input_id = format!("review-decision:{}", event.id);
    let assignment = format!(
        "Commit {commit} in integration candidate {candidate} of project {project} needs your decision under general/policy/commits: if it owes no independent review, run `instrukt review exempt --commit {commit} --basis <basis>`; if it owes review, delegate an independent commit-reviewer sub-thread under general/procedure/repository-authoring so it records a verdict via `instrukt review record`."
    );
    state
        .write::<_, StateError>(|tx| {
            inputs::retain(
                tx,
                &target,
                &Entry {
                    id: &input_id,
                    kind: InputKind::Event,
                    assignment: Some(&assignment),
                    source_at: Some(&source_at),
                    arrived_at: now,
                    intent: Intent::Asap,
                    content: &envelope,
                },
            )
        })
        .map_err(|error| failure("review-decision-needed", &error))?;
    signal_wakeup(wakeup);
    tracing::info!(
        event = "review_decision_input_retained",
        project,
        candidate,
        commit,
        session = %target
    );
    Ok(json!({"delivered": 1}))
}

fn required_str<'a>(
    event: &'a EventEnvelope,
    field: &str,
    stage: &str,
) -> Result<&'a str, ReactionError> {
    event
        .data
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| {
            failure(
                stage,
                &format!(
                    "event `{}` missing string field `{field}`",
                    event.event_type
                ),
            )
        })
}

fn signal_wakeup(wakeup: &tokio::sync::mpsc::Sender<()>) {
    match wakeup.try_send(()) {
        Ok(()) | Err(tokio::sync::mpsc::error::TrySendError::Full(())) => {}
        Err(tokio::sync::mpsc::error::TrySendError::Closed(())) => tracing::debug!(
            event = "review_delivery_coordinator_stopped",
            "retained review delivery inputs remain durable for the next invocation"
        ),
    }
}

#[cfg(test)]
mod tests {
    use instrukt_core::home::Home;
    use instrukt_core::ids::{CommitSha, ProjectSlug};

    use super::*;
    use crate::events::{EmissionContext, Event, EventHomeOwner};
    use crate::state;

    fn sha(c: char) -> CommitSha {
        CommitSha::parse(&c.to_string().repeat(40)).unwrap()
    }

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn emission_context(now: Timestamp) -> EmissionContext {
        EmissionContext {
            source: "computer-one".into(),
            time: now,
            project_owner: EventHomeOwner::Unresolved,
            caller_session: None,
        }
    }

    #[test]
    fn review_decision_needed_retains_event_input_for_author_session() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let state = RunnerState::new(&home);
        let now = at("2026-12-05T12:00:00Z");
        let project = ProjectSlug::parse("demo").unwrap();
        let candidate = sha('c');
        let commit = sha('d');
        let session = SessionRef::parse("t3:author-1").unwrap();

        let event = Event::ReviewDecisionNeeded {
            project,
            candidate,
            commit,
            session,
        }
        .envelope(&emission_context(now))
        .unwrap();

        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        let outcome = react(&state, &tx, &event, now).unwrap();
        assert_eq!(outcome, json!({"delivered": 1}));
        assert!(rx.try_recv().is_ok());

        let (kind, assignment): (String, Option<String>) = state
            .read(|conn, path| {
                conn.query_row(
                    "SELECT kind, assignment FROM runtime_inputs WHERE session = 'author-1'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(state::sql(path))
            })
            .unwrap()
            .unwrap();
        assert_eq!(kind, InputKind::Event.name());
        insta::assert_snapshot!(
            assignment.unwrap(),
            @"Commit dddddddddddddddddddddddddddddddddddddddd in integration candidate cccccccccccccccccccccccccccccccccccccccc of project demo needs your decision under general/policy/commits: if it owes no independent review, run `instrukt review exempt --commit dddddddddddddddddddddddddddddddddddddddd --basis <basis>`; if it owes review, delegate an independent commit-reviewer sub-thread under general/procedure/repository-authoring so it records a verdict via `instrukt review record`."
        );
    }

    #[test]
    fn review_decision_needed_declares_subject_related_session_and_occurrence_id() {
        use crate::events::{EventRef, ReferenceKind};
        let demo = ProjectSlug::parse("demo").unwrap();
        let head = sha('a');
        let candidate = sha('c');
        let now = at("2026-12-05T12:00:00Z");
        let ctx = emission_context(now);

        let decision = Event::ReviewDecisionNeeded {
            project: demo,
            candidate,
            commit: head.clone(),
            session: SessionRef::parse("t3:author-1").unwrap(),
        };
        let dec_env = decision.envelope(&ctx).unwrap();
        assert_eq!(dec_env.event_type, Event::REVIEW_DECISION_NEEDED);
        assert_eq!(
            dec_env.subject,
            EventRef::new(ReferenceKind::Commit, &format!("demo/{head}")).unwrap()
        );
        assert_eq!(
            dec_env.related,
            vec![EventRef::new(ReferenceKind::Session, "t3:author-1").unwrap()]
        );
        let mut same_author_new_candidate = decision.clone();
        if let Event::ReviewDecisionNeeded { candidate, .. } = &mut same_author_new_candidate {
            *candidate = sha('d');
        }
        assert_eq!(
            decision.occurrence_id(),
            same_author_new_candidate.occurrence_id(),
            "deduplicated once per (project, commit, session)"
        );
    }
}
