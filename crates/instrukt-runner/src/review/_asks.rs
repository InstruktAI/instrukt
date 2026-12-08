//! Author decision asks for a held integration candidate
//! (`project/instrukt/spec/feature/runner/pull-request-review`, Asking a
//! held candidate's authors): emits `Event::ReviewDecisionNeeded` through the
//! event log once per `(project, commit, session)` (deduplicated by occurrence
//! ID), letting the retained NATS `review-delivery` consumer queue
//! session-addressed delivery into `runtime_inputs`. No feature-local table or
//! retry loop exists.

use instrukt_core::ids::{CommitSha, ProjectSlug};

use super::{HeldCandidate, PresenceAnswer, ReviewPass};
use crate::events::{Event, HeldCommitFact, HeldDecision, HeldSessionFact};
use crate::state;

/// The runner's acts for a held candidate: each session workflow names is
/// asked once via `Event::ReviewDecisionNeeded`, the sessions the runtime could
/// not say about are reported to the operator, and the integrator is told once
/// every session is answered.
pub(super) fn act(
    pass: &ReviewPass<'_>,
    candidate: &CommitSha,
    held: &HeldCandidate,
) -> Result<(), String> {
    let project = &pass.project.slug;
    let unanswered: Vec<String> = held
        .unanswered()
        .map(|(commit, session)| {
            tracing::warn!(event = "review_presence_unanswered", project = %project, candidate = %candidate, commit = %commit, session = %session);
            format!("{session} (commit {commit})")
        })
        .collect();
    for (commit, session) in &held.asks {
        let outcome = pass
            .log
            .log(&Event::ReviewDecisionNeeded {
                project: project.clone(),
                candidate: candidate.clone(),
                commit: commit.clone(),
                session: session.clone(),
            })
            .map_err(|error| error.to_string())?;
        if outcome == crate::events::AppendOutcome::Appended {
            tracing::info!(
                event = "review_decision_needed_emitted",
                project = %project,
                candidate = %candidate,
                commit = %commit,
                session = %session
            );
        }
    }
    presence_status(
        pass.home,
        project,
        (!unanswered.is_empty())
            .then(|| unanswered.join(", "))
            .as_deref(),
    );
    if held.answered {
        let commits = held
            .commits
            .iter()
            .map(|held| HeldCommitFact {
                commit: held.commit.clone(),
                sessions: held
                    .sessions
                    .iter()
                    .map(|(session, answer)| HeldSessionFact {
                        session: session.clone(),
                        decision: match answer {
                            PresenceAnswer::Held => HeldDecision::Asked,
                            PresenceAnswer::NotHeld | PresenceAnswer::CannotSay => {
                                HeldDecision::NotHeld
                            }
                        },
                    })
                    .collect(),
            })
            .collect();
        pass.log
            .log(&Event::CandidateHeld {
                project: project.clone(),
                candidate: candidate.clone(),
                commits,
                gate_holds: Vec::new(),
            })
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// The operator's report of the sessions the runtime could not say about in
/// the project's latest held-candidate derivation (`instrukt events
/// status`); none removes it.
pub(super) fn presence_status(
    home: &instrukt_core::home::Home,
    project: &ProjectSlug,
    unanswered: Option<&str>,
) {
    let failure = unanswered.map(|sessions| {
        format!("the runtime could not say whether it holds these authoring sessions of the held candidate: {sessions}")
    });
    state::worker_state(
        home,
        &format!("review-presence:{project}"),
        failure.as_deref(),
    );
}

#[cfg(test)]
mod tests {
    use instrukt_core::home::Home;
    use instrukt_core::ids::{CommitSha, ProjectSlug, SessionRef};

    use crate::event_log::DbEventLog;
    use crate::events::{AppendOutcome, Event};
    use crate::state::RunnerState;

    fn sha(c: char) -> CommitSha {
        CommitSha::parse(&c.to_string().repeat(40)).unwrap()
    }

    #[test]
    fn review_decision_needed_deduplicates_per_project_commit_and_session() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let state = RunnerState::new(&home);
        let log = DbEventLog::new(state, "2026-12-05T12:00:00Z".parse().unwrap());
        let project = ProjectSlug::parse("demo").unwrap();
        let session = SessionRef::parse("t3:author-1").unwrap();

        let first = log
            .log(&Event::ReviewDecisionNeeded {
                project: project.clone(),
                candidate: sha('a'),
                commit: sha('b'),
                session: session.clone(),
            })
            .unwrap();
        assert_eq!(first, AppendOutcome::Appended);

        let second_candidate = log
            .log(&Event::ReviewDecisionNeeded {
                project: project.clone(),
                candidate: sha('c'),
                commit: sha('b'),
                session: session.clone(),
            })
            .unwrap();
        assert_eq!(second_candidate, AppendOutcome::AlreadyLogged);

        let other_commit = log
            .log(&Event::ReviewDecisionNeeded {
                project,
                candidate: sha('c'),
                commit: sha('d'),
                session,
            })
            .unwrap();
        assert_eq!(other_commit, AppendOutcome::Appended);
    }
}
