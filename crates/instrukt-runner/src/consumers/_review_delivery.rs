//! Retained NATS consumer delivering session-addressed review outcome and
//! author-decision events into `runtime_inputs` (`kind: event`) without
//! calling any runtime adapter (`project/instrukt/spec/feature/runner/requested-review`,
//! `project/instrukt/spec/feature/runner/pull-request-review`).

use std::collections::BTreeMap;
use std::sync::Arc;

use instrukt_core::ids::SessionRef;
use instrukt_core::state_db::rusqlite::params;
use jiff::Timestamp;
use serde_json::{Value, json};

use super::{Consumer, Interest, ReactionError};
use crate::events::{EventEnvelope, HomeKind, ReferenceKind, TypePattern};
use crate::inputs::{self, Entry, InputKind, Intent};
use crate::state::{self, RunnerState, StateError};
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
                TypePattern::parse("runner.review_recorded")?,
                TypePattern::parse("runner.review_decision_needed")?,
            ],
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
        "runner.review_recorded" => deliver_review_recorded(state, wakeup, event, now),
        "runner.review_decision_needed" => {
            deliver_review_decision_needed(state, wakeup, event, now)
        }
        other => Ok(json!({"ignored": other})),
    }
}

fn deliver_review_recorded(
    state: &RunnerState,
    wakeup: &tokio::sync::mpsc::Sender<()>,
    event: &EventEnvelope,
    now: Timestamp,
) -> Result<Value, ReactionError> {
    let project = required_str(event, "project", "review-recorded")?;
    let head = required_str(event, "head", "review-recorded")?;
    let recipients = askers_for_head(state, project, head)
        .map_err(|error| failure("review-recorded", &error))?;
    if recipients.is_empty() {
        return Ok(json!({"delivered": 0}));
    }
    let envelope = event
        .encode()
        .map_err(|error| failure("review-recorded", &error))?;
    let source_at = event.time.timestamp().to_string();
    let input_id = format!("review-recorded:{}", event.id);
    let show = format!("instrukt review show {head}");
    let count = recipients.len();
    state
        .write::<_, StateError>(|tx| {
            for (asker, report) in &recipients {
                let assignment = format!("report={report}; show={show}");
                inputs::retain(
                    tx,
                    asker,
                    &Entry {
                        id: &input_id,
                        kind: InputKind::Event,
                        assignment: Some(&assignment),
                        source_at: Some(&source_at),
                        arrived_at: now,
                        intent: Intent::Asap,
                        content: &envelope,
                    },
                )?;
            }
            Ok(())
        })
        .map_err(|error| failure("review-recorded", &error))?;
    signal_wakeup(wakeup);
    tracing::info!(
        event = "review_recorded_inputs_retained",
        project,
        head,
        count
    );
    Ok(json!({"delivered": count}))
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
        "Commit {commit} in integration candidate {candidate} of project {project} needs your decision under general/policy/commits: if it owes no independent review, run `instrukt review exempt --commit {commit} --basis <basis>`; if it owes review, run `instrukt review start`."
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

/// Distinct `(asker, report)` pairs from logged `runner.review_requested`
/// events for `(project, head)`, taking each asker's latest requested report
/// destination in event sequence order.
fn askers_for_head(
    state: &RunnerState,
    project: &str,
    head: &str,
) -> Result<BTreeMap<SessionRef, String>, StateError> {
    Ok(state
        .read(|conn, path| {
            let sql = state::sql(path);
            let mut statement = conn
                .prepare(
                    "SELECT json_extract(payload, '$.asker'), json_extract(payload, '$.report')
                     FROM events
                     WHERE name = 'runner.review_requested'
                       AND project = ?1
                       AND json_extract(payload, '$.head') = ?2
                     ORDER BY seq ASC",
                )
                .map_err(&sql)?;
            let rows = statement
                .query_map(params![project, head], |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                    ))
                })
                .map_err(&sql)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(&sql)?;
            let mut recipients = BTreeMap::new();
            for (asker, report) in rows {
                let (Some(asker), Some(report)) = (asker, report) else {
                    continue;
                };
                if let Ok(session) = SessionRef::parse(&asker) {
                    recipients.insert(session, report);
                }
            }
            Ok(recipients)
        })?
        .unwrap_or_default())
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
    use crate::event_log::DbEventLog;
    use crate::events::{EmissionContext, Event, EventHomeOwner, RequestedReviewKind};
    use crate::interfaces::HeadVerdictValue;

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
    fn review_recorded_retains_event_inputs_for_distinct_askers_with_latest_report() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let state = RunnerState::new(&home);
        let now = at("2026-12-05T12:00:00Z");
        let log = DbEventLog::new(state.clone(), now);
        let project = ProjectSlug::parse("demo").unwrap();
        let head = sha('a');
        let base = sha('b');
        let asker1 = SessionRef::parse("t3:author-1").unwrap();
        let asker2 = SessionRef::parse("t3:author-2").unwrap();
        let reviewer = SessionRef::parse("t3:reviewer-1").unwrap();

        log.log(&Event::ReviewRequested {
            project: project.clone(),
            kind: RequestedReviewKind::Review,
            worktree: "/tmp/wt".into(),
            branch: "feat".into(),
            head: head.clone(),
            base: base.clone(),
            report: "/tmp/r1.md".into(),
            prior_report: None,
            prior_report_digest: None,
            disposition: None,
            disposition_digest: None,
            challenged_version: None,
            routing_subject: None,
            sources: Vec::new(),
            asker: Some(asker1.clone()),
        })
        .unwrap();
        log.log(&Event::ReviewRequested {
            project: project.clone(),
            kind: RequestedReviewKind::Dispute,
            worktree: "/tmp/wt".into(),
            branch: "feat".into(),
            head: head.clone(),
            base: base.clone(),
            report: "/tmp/r1-dispute.md".into(),
            prior_report: Some("/tmp/r1.md".into()),
            prior_report_digest: Some("sha256:prior1".into()),
            disposition: Some("/tmp/disp.md".into()),
            disposition_digest: Some("sha256:disp1".into()),
            challenged_version: Some(1),
            routing_subject: None,
            sources: Vec::new(),
            asker: Some(asker1.clone()),
        })
        .unwrap();
        log.log(&Event::ReviewRequested {
            project: project.clone(),
            kind: RequestedReviewKind::Review,
            worktree: "/tmp/wt".into(),
            branch: "feat".into(),
            head: head.clone(),
            base: base.clone(),
            report: "/tmp/r2.md".into(),
            prior_report: None,
            prior_report_digest: None,
            disposition: None,
            disposition_digest: None,
            challenged_version: None,
            routing_subject: None,
            sources: Vec::new(),
            asker: Some(asker2.clone()),
        })
        .unwrap();

        let recorded = Event::ReviewRecorded {
            project: project.clone(),
            head: head.clone(),
            base,
            verdict: HeadVerdictValue::Approve,
            version: 1,
            report_digest: "sha256:abc".into(),
            reviewer,
            recorded_at: now,
        }
        .envelope(&emission_context(now))
        .unwrap();

        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        let outcome = react(&state, &tx, &recorded, now).unwrap();
        assert_eq!(outcome, json!({"delivered": 2}));
        assert!(rx.try_recv().is_ok());

        let rows: Vec<(String, String, Option<String>)> = state
            .read(|conn, path| {
                let mut q = conn
                    .prepare(
                        "SELECT runtime || ':' || session, kind, assignment
                         FROM runtime_inputs ORDER BY session",
                    )
                    .map_err(state::sql(path))?;
                q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .map_err(state::sql(path))?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(state::sql(path))
            })
            .unwrap()
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, "t3:author-1");
        assert_eq!(rows[0].1, InputKind::Event.name());
        assert_eq!(
            rows[0].2.as_deref(),
            Some(format!("report=/tmp/r1-dispute.md; show=instrukt review show {head}").as_str())
        );
        assert_eq!(rows[1].0, "t3:author-2");
        assert_eq!(rows[1].1, InputKind::Event.name());
        assert_eq!(
            rows[1].2.as_deref(),
            Some(format!("report=/tmp/r2.md; show=instrukt review show {head}").as_str())
        );

        // Replaying the same event is idempotent.
        let again = react(&state, &tx, &recorded, now).unwrap();
        assert_eq!(again, json!({"delivered": 2}));
        let count: i64 = state
            .read(|conn, path| {
                conn.query_row("SELECT count(*) FROM runtime_inputs", [], |r| r.get(0))
                    .map_err(state::sql(path))
            })
            .unwrap()
            .unwrap();
        assert_eq!(count, 2);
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
            @"Commit dddddddddddddddddddddddddddddddddddddddd in integration candidate cccccccccccccccccccccccccccccccccccccccc of project demo needs your decision under general/policy/commits: if it owes no independent review, run `instrukt review exempt --commit dddddddddddddddddddddddddddddddddddddddd --basis <basis>`; if it owes review, run `instrukt review start`."
        );
    }

    #[test]
    fn review_events_declare_subjects_related_sessions_and_deterministic_occurrence_ids() {
        use crate::events::{EventRef, ReferenceKind};
        let demo = ProjectSlug::parse("demo").unwrap();
        let head = sha('a');
        let base = sha('b');
        let candidate = sha('c');
        let now = at("2026-12-05T12:00:00Z");
        let ctx = emission_context(now);

        let requested = Event::ReviewRequested {
            project: demo.clone(),
            kind: RequestedReviewKind::Review,
            worktree: "/tmp/wt".into(),
            branch: "feature/x".into(),
            head: head.clone(),
            base: base.clone(),
            report: "/tmp/report.md".into(),
            prior_report: None,
            prior_report_digest: None,
            disposition: None,
            disposition_digest: None,
            challenged_version: None,
            routing_subject: None,
            sources: vec!["sdlc/policy/rust/core".into()],
            asker: Some(SessionRef::parse("t3:author-1").unwrap()),
        };
        let req_env = requested.envelope(&ctx).unwrap();
        assert_eq!(req_env.event_type, Event::REVIEW_REQUESTED);
        assert_eq!(
            req_env.subject,
            EventRef::new(ReferenceKind::RepositoryRef, "demo/refs/heads/feature/x").unwrap()
        );
        assert_eq!(
            req_env.related,
            vec![EventRef::new(ReferenceKind::Session, "t3:author-1").unwrap()]
        );
        assert_eq!(requested.occurrence_id(), requested.clone().occurrence_id());

        let mut rerouted = requested.clone();
        if let Event::ReviewRequested {
            routing_subject, ..
        } = &mut rerouted
        {
            *routing_subject = Some("repository_ref:demo/refs/heads/original".into());
        }
        assert_eq!(
            rerouted.envelope(&ctx).unwrap().subject,
            EventRef::new(ReferenceKind::RepositoryRef, "demo/refs/heads/original").unwrap()
        );
        assert_eq!(
            requested.occurrence_id(),
            rerouted.occurrence_id(),
            "routing_subject overrides envelope subject without altering occurrence identity"
        );

        let recorded = Event::ReviewRecorded {
            project: demo.clone(),
            head: head.clone(),
            base,
            verdict: HeadVerdictValue::Approve,
            version: 1,
            report_digest: "sha256:1234".into(),
            reviewer: SessionRef::parse("t3:reviewer-1").unwrap(),
            recorded_at: now,
        };
        let rec_env = recorded.envelope(&ctx).unwrap();
        assert_eq!(rec_env.event_type, Event::REVIEW_RECORDED);
        assert_eq!(
            rec_env.subject,
            EventRef::new(ReferenceKind::Commit, &format!("demo/{head}")).unwrap()
        );
        assert_eq!(
            rec_env.related,
            vec![EventRef::new(ReferenceKind::Session, "t3:reviewer-1").unwrap()]
        );
        let mut recorded_v2 = recorded.clone();
        if let Event::ReviewRecorded { version, .. } = &mut recorded_v2 {
            *version = 2;
        }
        assert_ne!(recorded.occurrence_id(), recorded_v2.occurrence_id());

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
    fn repeat_disputes_distinguish_challenged_version_and_artifact_digests_at_same_paths() {
        let dispute_v1 = Event::ReviewRequested {
            project: ProjectSlug::parse("demo").unwrap(),
            kind: RequestedReviewKind::Dispute,
            worktree: "/tmp/wt".into(),
            branch: "feature/x".into(),
            head: sha('a'),
            base: sha('b'),
            report: "/tmp/dispute.md".into(),
            prior_report: Some("/tmp/prior.md".into()),
            prior_report_digest: Some("sha256:prior-v1".into()),
            disposition: Some("/tmp/disp.md".into()),
            disposition_digest: Some("sha256:disp-v1".into()),
            challenged_version: Some(1),
            routing_subject: None,
            sources: Vec::new(),
            asker: Some(SessionRef::parse("t3:author-1").unwrap()),
        };
        assert_eq!(
            dispute_v1.occurrence_id(),
            dispute_v1.clone().occurrence_id(),
            "identical retry deduplicates"
        );

        let mut dispute_v2 = dispute_v1.clone();
        if let Event::ReviewRequested {
            challenged_version, ..
        } = &mut dispute_v2
        {
            *challenged_version = Some(2);
        }
        assert_ne!(
            dispute_v1.occurrence_id(),
            dispute_v2.occurrence_id(),
            "challenging a newly recorded verdict version at the same paths emits a new occurrence"
        );

        let mut amended_disposition = dispute_v1.clone();
        if let Event::ReviewRequested {
            disposition_digest, ..
        } = &mut amended_disposition
        {
            *disposition_digest = Some("sha256:disp-v2".into());
        }
        assert_ne!(
            dispute_v1.occurrence_id(),
            amended_disposition.occurrence_id(),
            "amending disposition content at the same path emits a new occurrence"
        );

        let mut amended_prior = dispute_v1.clone();
        if let Event::ReviewRequested {
            prior_report_digest,
            ..
        } = &mut amended_prior
        {
            *prior_report_digest = Some("sha256:prior-v2".into());
        }
        assert_ne!(
            dispute_v1.occurrence_id(),
            amended_prior.occurrence_id(),
            "changing prior_report content at the same path emits a new occurrence"
        );
    }
}
