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
            patterns: vec![
                TypePattern::parse("runner.review_decision_needed")?,
                TypePattern::parse("runner.review_input_received")?,
            ],
            own_computer_only: true,
            external_on_reacting: false,
            subject_kinds: vec![ReferenceKind::Commit, ReferenceKind::PullRequest],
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
        "runner.review_input_received" => deliver_review_input_received(state, wakeup, event, now),
        other => Ok(json!({"ignored": other})),
    }
}

fn deliver_review_input_received(
    state: &RunnerState,
    wakeup: &tokio::sync::mpsc::Sender<()>,
    event: &EventEnvelope,
    now: Timestamp,
) -> Result<Value, ReactionError> {
    let project = required_str(event, "project", "review-input-received")?;
    let pull_request = event
        .data
        .get("pull_request")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            failure(
                "review-input-received",
                &format!(
                    "event `{}` missing u64 field `pull_request`",
                    event.event_type
                ),
            )
        })?;
    let head = required_str(event, "head", "review-input-received")?;
    let comment_key = required_str(event, "comment_key", "review-input-received")?;
    let surface_kind = required_str(event, "surface_kind", "review-input-received")?;
    let session_text = required_str(event, "target_session", "review-input-received")?;
    let target = SessionRef::parse(session_text)
        .map_err(|error| failure("review-input-received", &error))?;
    let envelope = event
        .encode()
        .map_err(|error| failure("review-input-received", &error))?;
    let source_at = event.time.timestamp().to_string();
    let input_id = format!("review-input:{}", event.id);
    let assignment = format!(
        "Pull request #{pull_request} (head {head}) of project {project}: co-review input on {surface_kind} ({comment_key}); inspect via `instrukt review read --pull {pull_request} --comment {comment_key}`."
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
        .map_err(|error| failure("review-input-received", &error))?;
    signal_wakeup(wakeup);
    tracing::info!(
        event = "review_input_retained",
        project,
        pull_request,
        head,
        comment_key,
        session = %target
    );
    Ok(json!({"delivered": 1}))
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
        "Commit {commit} in integration candidate {candidate} of project {project} needs your decision under general/policy/commits: if it owes no independent review, run `instrukt review exempt --commit {commit} --basis <basis>`; if it owes review, follow general/procedure/repository-authoring."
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
            @"Commit dddddddddddddddddddddddddddddddddddddddd in integration candidate cccccccccccccccccccccccccccccccccccccccc of project demo needs your decision under general/policy/commits: if it owes no independent review, run `instrukt review exempt --commit dddddddddddddddddddddddddddddddddddddddd --basis <basis>`; if it owes review, follow general/procedure/repository-authoring."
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

    #[test]
    fn review_input_received_retains_coordinates_only_input_for_target_reviewer() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let state = RunnerState::new(&home);
        let now = at("2026-12-05T12:00:00Z");
        let project = ProjectSlug::parse("demo").unwrap();
        let head = sha('e');
        let base = sha('b');
        let session = SessionRef::parse("t3:reviewer-1").unwrap();

        let event = Event::ReviewInputReceived {
            project,
            pull_request: 17,
            head,
            base,
            todo: None,
            comment_key: "pr_review_comment:99".into(),
            surface_kind: crate::events::CoreviewSurface::PrReviewComments,
            thread_key: "review:99".into(),
            diff_path: Some("src/lib.rs".into()),
            diff_line: Some(42),
            target_session: session,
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
                    "SELECT kind, assignment FROM runtime_inputs WHERE session = 'reviewer-1'",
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
            @"Pull request #17 (head eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee) of project demo: co-review input on pr_review_comments (pr_review_comment:99); inspect via `instrukt review read --pull 17 --comment pr_review_comment:99`."
        );
    }

    #[test]
    fn review_input_and_successor_events_declare_pull_subject_related_session_and_occurrence_id() {
        use crate::events::{EventRef, ReferenceKind};
        let demo = ProjectSlug::parse("demo").unwrap();
        let head = sha('e');
        let base = sha('b');
        let ctx = emission_context(at("2026-12-05T12:00:00Z"));

        let received = Event::ReviewInputReceived {
            project: demo.clone(),
            pull_request: 17,
            head: head.clone(),
            base: base.clone(),
            todo: None,
            comment_key: "pr_review:5".into(),
            surface_kind: crate::events::CoreviewSurface::PrReviews,
            thread_key: "pr:17".into(),
            diff_path: None,
            diff_line: None,
            target_session: SessionRef::parse("t3:rev-1").unwrap(),
        };
        let rec_env = received.envelope(&ctx).unwrap();
        assert_eq!(rec_env.event_type, Event::REVIEW_INPUT_RECEIVED);
        assert_eq!(
            rec_env.subject,
            EventRef::new(ReferenceKind::PullRequest, "demo/17").unwrap()
        );
        assert_eq!(
            rec_env.related,
            vec![EventRef::new(ReferenceKind::Session, "t3:rev-1").unwrap()]
        );

        let successor = Event::ReviewSuccessorNeeded {
            project: demo.clone(),
            pull_request: 17,
            head: head.clone(),
            base: base.clone(),
            todo: None,
            comment_key: "pr_review:5".into(),
            surface_kind: crate::events::CoreviewSurface::PrReviews,
            thread_key: "pr:17".into(),
            diff_path: None,
            diff_line: None,
            original_session: SessionRef::parse("t3:rev-1").unwrap(),
        };
        let suc_env = successor.envelope(&ctx).unwrap();
        assert_eq!(suc_env.event_type, Event::REVIEW_SUCCESSOR_NEEDED);
        assert_eq!(
            suc_env.subject,
            EventRef::new(ReferenceKind::PullRequest, "demo/17").unwrap()
        );
        assert_eq!(
            suc_env.related,
            vec![EventRef::new(ReferenceKind::Session, "t3:rev-1").unwrap()]
        );
        // Live-reviewer and successor routes share one occurrence id per input piece so
        // an input handed to a successor is never delivered again via review_input_received.
        assert_eq!(received.occurrence_id(), successor.occurrence_id());

        let other_input = Event::ReviewInputReceived {
            project: demo,
            pull_request: 17,
            head,
            base,
            todo: None,
            comment_key: "pr_review:6".into(),
            surface_kind: crate::events::CoreviewSurface::PrReviews,
            thread_key: "pr:17".into(),
            diff_path: None,
            diff_line: None,
            target_session: SessionRef::parse("t3:rev-2").unwrap(),
        };
        assert_ne!(received.occurrence_id(), other_input.occurrence_id());
    }
}
