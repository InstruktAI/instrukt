//! How this computer learns what changes on GitHub, in words for a person
//! (`instrukt events status`): which projects learn it only by asking, and
//! which integration candidates wait for a result
//! (`project/instrukt/spec/feature/runner/event-activation`, Awaited reads).

use std::time::Duration;

use instrukt_core::config::{AdmittedProject, Candidate};
use instrukt_core::github;
use instrukt_core::home::Home;
use instrukt_core::state_db::rusqlite::{OptionalExtension as _, params};
use jiff::Timestamp;
use serde_json::{Value, json};

use crate::events::Event;
use crate::runner::{CANDIDATE_BOUND, ConnectionStanding, webhook_connection_standing};
use crate::state::{self, ReadSubjectKind, RunnerState, StateError, head_first_read};

/// Each project that no confirmed active GitHub webhook drives here, why, and
/// how long a change can take to be noticed.
pub(super) fn learned_by_asking(home: &Home, candidate: &Candidate, sweep: Duration) -> Vec<Value> {
    let state = RunnerState::new(home);
    let events_run = candidate.generation.events_admitted();
    let ingress_url = candidate
        .generation
        .global()
        .agreed_ingress()
        .and_then(|agreed| agreed.url);
    on_github(home, candidate)
        .filter_map(|project| {
            let ConnectionStanding::NotConnected { reason: why } = webhook_connection_standing(
                &state,
                &project.slug,
                &project.config,
                events_run,
                ingress_url.as_deref(),
            ) else {
                return None;
            };
            let name = project.slug.as_str();
            let pulls = if project.review {
                ", and a new or changed pull request"
            } else {
                ""
            };
            let sweep = in_words(sweep);
            Some(json!({
                "project": name,
                "message": format!(
                    "{name} learns what changes on GitHub only by asking, because {why}. \
                     While the runner service runs, it notices within about two minutes that \
                     the CI of a waiting candidate or of the newest commit on main has \
                     finished{pulls}. Anything else, such as an edited issue or a review \
                     comment, can take up to {sweep} (`runner.sweep`)."
                ),
            }))
        })
        .collect()
}

/// Each integration candidate that waits for a result, since when, and how
/// often GitHub is still asked about it.
pub(super) fn candidates_waiting(
    home: &Home,
    candidate: &Candidate,
    sweep: Duration,
    now: Timestamp,
) -> Result<Vec<Value>, StateError> {
    let state = RunnerState::new(home);
    let events_run = candidate.generation.events_admitted();
    let ingress_url = candidate
        .generation
        .global()
        .agreed_ingress()
        .and_then(|agreed| agreed.url);
    let mut waiting = Vec::new();
    for project in on_github(home, candidate) {
        let Some((commit, since)) =
            head_first_read(&state, &project.slug, ReadSubjectKind::Candidate)?
        else {
            continue;
        };
        if has_result(&state, project.slug.as_str(), commit.as_str())? {
            continue;
        }
        let name = project.slug.as_str();
        let connected = webhook_connection_standing(
            &state,
            &project.slug,
            &project.config,
            events_run,
            ingress_url.as_deref(),
        )
        .is_connected();
        let until = since.saturating_add(CANDIDATE_BOUND).unwrap_or(since);
        let asked = if connected {
            format!(
                "GitHub's webhook delivers changes for it, and the runner also checks every {}.",
                in_words(sweep)
            )
        } else if now < until {
            format!(
                "While an answer from GitHub is missing, the runner service asks for it about \
                 once a minute until {until}."
            )
        } else {
            format!(
                "GitHub is now asked about it only every {} and when it reports a change. \
                 Most often a check that main requires never started: compare the checks on \
                 this commit with the ones main requires.",
                in_words(sweep)
            )
        };
        waiting.push(json!({
            "project": name,
            "commit": commit.as_str(),
            "since": since.to_string(),
            "message": format!(
                "The integration candidate {} of {name} has waited for a result since {since}. {asked}",
                &commit.as_str()[..10]
            ),
        }));
    }
    Ok(waiting)
}

/// The projects the runner considers here whose code is on GitHub. One whose
/// code host cannot be read is kept: the configuration findings name that.
fn on_github<'a>(
    home: &Home,
    candidate: &'a Candidate,
) -> impl Iterator<Item = &'a AdmittedProject> {
    let api_url = github::api_url(home).ok();
    candidate
        .generation
        .projects()
        .iter()
        .filter(|project| project.switched)
        .filter(move |project| {
            !api_url.as_ref().is_some_and(|api_url| {
                matches!(
                    github::code_host(&project.config, api_url, &project.checkout),
                    Ok(github::CodeHost::Elsewhere { .. })
                )
            })
        })
}

fn has_result(state: &RunnerState, project: &str, commit: &str) -> Result<bool, StateError> {
    let found = state.read(|conn, path| {
        conn.query_row(
            "SELECT 1 FROM events
             WHERE name = ?1 AND project = ?2 AND json_extract(payload, '$.candidate') = ?3
             LIMIT 1",
            params![Event::CI_COMPLETED, project, commit],
            |_| Ok(()),
        )
        .optional()
        .map_err(state::sql(path))
    })?;
    Ok(found.flatten().is_some())
}

/// `30 minutes`, `2 hours`, `90 seconds`.
fn in_words(duration: Duration) -> String {
    let secs = duration.as_secs();
    let (count, unit) = if secs.is_multiple_of(3600) {
        (secs / 3600, "hour")
    } else if secs.is_multiple_of(60) {
        (secs / 60, "minute")
    } else {
        (secs, "second")
    };
    if count == 1 {
        format!("1 {unit}")
    } else {
        format!("{count} {unit}s")
    }
}
