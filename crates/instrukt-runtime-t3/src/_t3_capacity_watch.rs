//! T3's stream of thread changes (`orchestration.subscribeShell`), read for
//! runs that end on a usage limit and for finished agent turns. What the row
//! says is only an invalidation sign; the runs themselves are read from the
//! thread's projection (`orchestration.getThreadProjection`), keeping a single
//! live subscription and token lease.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use instrukt_core::config::Env;
use instrukt_core::home::Home;
use instrukt_core::ids::{RunId, SessionRef};
use instrukt_runtime::{
    CapacityReport, CapacityResult, CapacityWatch, EndedTurn, EndedTurnOutcome, NativeCause,
    RuntimeError,
};
use jiff::Timestamp;
use serde::Deserialize;
use serde_json::Value;

use crate::_projection::RunStatus;
use crate::_t3_readiness::{
    Access, Issuing, ReadTokenLease, RpcFailure, TIMEOUT, get_thread_family, get_thread_projection,
    server_endpoint, stream_while,
};

/// A thread T3 does not have: its family is empty and still names the head of
/// the event sequence, for a fraction of what a snapshot costs.
const NO_THREAD: &str = "instrukt-event-head";

/// Upper bound on in-memory dedup state kept per watch connection lifetime so
/// long-lived daemons stay bounded; durable deduplication lives in runner state.
const MAX_TRACKED_THREADS: usize = 4_096;

#[derive(Deserialize)]
#[serde(tag = "kind")]
enum Item {
    /// The server caught up with the requested sequence.
    #[serde(rename = "synchronized")]
    Synchronized,
    /// The server cannot replay from the requested sequence.
    #[serde(rename = "snapshot-required")]
    SnapshotRequired,
    #[serde(rename = "thread.updated")]
    ThreadUpdated { sequence: u64, thread: Row },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    id: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    latest_run_id: Option<String>,
    #[serde(default)]
    last_error_class: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TurnProjection {
    thread: TurnThread,
    #[serde(default)]
    runs: Vec<TurnRun>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TurnThread {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    thread_id: Option<String>,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    archived_at: Option<String>,
    #[serde(default)]
    deleted_at: Option<String>,
    #[serde(default)]
    archived: Option<bool>,
    #[serde(default)]
    lineage: Option<TurnLineage>,
    #[serde(default)]
    delegated_from: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TurnLineage {
    #[serde(default)]
    relationship_to_parent: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TurnRun {
    id: String,
    #[serde(default)]
    ordinal: Option<u64>,
    #[serde(deserialize_with = "turn_run_status")]
    status: Option<RunStatus>,
    #[serde(default)]
    started_at: Option<String>,
    #[serde(default)]
    completed_at: Option<String>,
}

fn turn_run_status<'de, D>(deserializer: D) -> Result<Option<RunStatus>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let status = String::deserialize(deserializer)?;
    let spelling = serde::de::value::StrDeserializer::<serde::de::value::Error>::new(&status);
    Ok(RunStatus::deserialize(spelling).ok())
}

fn is_terminal_shell_status(status: &str) -> bool {
    matches!(
        status,
        "completed" | "failed" | "interrupted" | "cancelled" | "rolled_back" | "stopped" | "idle"
    )
}

/// Decodes runs that ran and reached an ended state (`Completed`, `Failed`,
/// `Interrupted`, or post-start `Cancelled`/`RolledBack` with `startedAt` and
/// `completedAt`) from an `orchestration.getThreadProjection` payload without
/// inventing missing timestamps; runs cancelled before starting are excluded.
pub(crate) fn ended_turns_from_projection(
    value: &Value,
    expected: &SessionRef,
) -> Result<Vec<EndedTurn>, RuntimeError> {
    let projection: TurnProjection = serde_json::from_value(value.clone())
        .map_err(|e| RuntimeError::Observation(format!("malformed thread projection: {e}")))?;
    let thread_id = projection
        .thread
        .id
        .as_deref()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            projection
                .thread
                .thread_id
                .as_deref()
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_default();
    if thread_id != expected.id.as_str() {
        return Err(RuntimeError::Observation(
            "thread projection identity does not match requested session".into(),
        ));
    }
    let delegated_child = projection
        .thread
        .lineage
        .as_ref()
        .and_then(|l| l.relationship_to_parent.as_deref())
        == Some("subagent")
        || projection
            .thread
            .delegated_from
            .as_ref()
            .is_some_and(|v| !v.is_null());
    let non_present = projection
        .thread
        .deleted_at
        .as_deref()
        .is_some_and(|s| !s.is_empty())
        || projection
            .thread
            .archived_at
            .as_deref()
            .is_some_and(|s| !s.is_empty())
        || projection.thread.archived == Some(true);

    let mut ordered: Vec<(usize, &TurnRun)> = projection.runs.iter().enumerate().collect();
    ordered.sort_by_key(|(idx, run)| (run.ordinal.unwrap_or(*idx as u64), *idx));

    let mut ended = Vec::new();
    for (_, run) in ordered {
        let ran = run.started_at.as_deref().is_some_and(|s| !s.is_empty());
        let outcome = match run.status {
            Some(RunStatus::Completed) => EndedTurnOutcome::Completed,
            Some(RunStatus::Failed) => EndedTurnOutcome::Failed,
            Some(RunStatus::Interrupted) => EndedTurnOutcome::Interrupted,
            Some(RunStatus::Cancelled | RunStatus::RolledBack) if ran => {
                EndedTurnOutcome::Interrupted
            }
            _ => continue,
        };
        let Some(completed_raw) = run.completed_at.as_deref().filter(|s| !s.is_empty()) else {
            continue;
        };
        let completed_at = completed_raw.parse::<Timestamp>().map_err(|e| {
            RuntimeError::Observation(format!("invalid projection completedAt timestamp: {e}"))
        })?;
        let Ok(turn) = RunId::parse(&run.id) else {
            continue;
        };
        ended.push(EndedTurn {
            session: expected.clone(),
            project_id: projection.thread.project_id.clone(),
            turn,
            outcome,
            completed_at: Some(completed_at),
            delegated_child,
            non_present,
        });
    }
    Ok(ended)
}

pub(crate) struct Watch {
    env: Env,
    /// A lease of its own: T3 closes a stream whose token is revoked, and the
    /// adapter's shared one is replaced by any read.
    lease: Arc<ReadTokenLease>,
    /// The last event read, so that a renewed connection goes on from it.
    /// Never stored: a new process starts at the head.
    read_through: Option<u64>,
    /// Last observed `latestRunId` per thread, to catch coalesced run-id
    /// transitions even when a newer run is already active on replay.
    last_run: BTreeMap<String, String>,
    /// Runs already reported from this watch instance per thread, avoiding
    /// redundant projection reads on post-turn metadata updates.
    reported_runs: BTreeMap<String, BTreeSet<String>>,
}

impl Watch {
    pub(crate) fn new(env: Env, issuing: Issuing) -> Self {
        Self {
            env,
            lease: Arc::new(ReadTokenLease::with_label("instrukt-run-watch", issuing)),
            read_through: None,
            last_run: BTreeMap::new(),
            reported_runs: BTreeMap::new(),
        }
    }

    fn head(&self, home: &Home) -> Result<u64, RuntimeError> {
        get_thread_family(home, &self.env, Some(&self.lease), NO_THREAD, TIMEOUT)?
            ["snapshotSequence"]
            .as_u64()
            .ok_or_else(|| unavailable("the event sequence is missing from a thread family"))
    }

    /// Reads one connection's worth of changes: until its token is due.
    fn read(
        &mut self,
        home: &Home,
        report: &mut dyn FnMut(CapacityReport<'_>),
    ) -> Result<(), RuntimeError> {
        let (after, gap) = match self.read_through {
            Some(sequence) => (sequence, false),
            None => (self.head(home)?, true),
        };
        let endpoint = server_endpoint(home, &self.env)?;
        let token = self.lease.get_or_issue(TIMEOUT)?;
        let Self {
            env,
            lease,
            read_through,
            last_run,
            reported_runs,
        } = self;
        *read_through = Some(after);
        let outcome = stream_while(
            &endpoint,
            &token.secret,
            "orchestration.subscribeShell",
            &serde_json::json!({
                "afterSequence": after,
                "httpSnapshotFallback": true,
                "requestCompletionMarker": true,
            }),
            &|| lease.holds(&token.secret),
            &mut |value| {
                let item = Item::deserialize(value)
                    .map_err(|_| unavailable("unrecognized thread change"))?;
                match item {
                    Item::Synchronized => report(CapacityReport::Watching { gap }),
                    Item::SnapshotRequired => {
                        *read_through = None;
                        return Err(unavailable("too far behind to replay thread changes"));
                    }
                    Item::ThreadUpdated { sequence, thread } => {
                        inspect_thread_update(
                            home,
                            env,
                            lease,
                            &thread,
                            last_run,
                            reported_runs,
                            report,
                        );
                        // Only these are replayed in order: what T3 sends about
                        // projects first already carries its newest sequence.
                        *read_through = Some(sequence);
                    }
                    Item::Other => {}
                }
                Ok(())
            },
        );
        match outcome {
            Ok(()) => Ok(()),
            // The next connection starts at the head, with a gap.
            Err(_) if self.read_through.is_none() => Ok(()),
            Err(RpcFailure::Unauthorized(error)) => {
                self.lease.invalidate_if_matching(&token.secret);
                Err(error)
            }
            Err(error) => Err(error.into_dispatch().into_inner()),
        }
    }
}

/// Inspects a single `thread.updated` invalidation, issuing at most one
/// `getThreadProjection` RPC when quota exhaustion, a terminal shell status
/// with an unreported run, or a coalesced run-id transition is observed.
fn inspect_thread_update(
    home: &Home,
    env: &Env,
    lease: &ReadTokenLease,
    thread: &Row,
    last_run: &mut BTreeMap<String, String>,
    reported_runs: &mut BTreeMap<String, BTreeSet<String>>,
    report: &mut dyn FnMut(CapacityReport<'_>),
) {
    let needs_quota = thread.last_error_class.as_deref() == Some("usage_limit");
    let run_changed = thread.latest_run_id.as_deref().is_some_and(|run| {
        last_run
            .get(&thread.id)
            .is_some_and(|previous| previous != run)
    });
    let terminal_shell = thread
        .status
        .as_deref()
        .is_some_and(is_terminal_shell_status);
    let unreported_terminal = terminal_shell
        && thread.latest_run_id.as_deref().is_none_or(|run| {
            !reported_runs
                .get(&thread.id)
                .is_some_and(|seen| seen.contains(run))
        });

    if !needs_quota && !run_changed && !unreported_terminal {
        if let Some(run_id) = thread.latest_run_id.as_deref().filter(|s| !s.is_empty()) {
            if last_run.len() >= MAX_TRACKED_THREADS && !last_run.contains_key(&thread.id) {
                last_run.clear();
            }
            last_run.insert(thread.id.clone(), run_id.to_owned());
        }
        return;
    }

    let issuing = Issuing::default();
    let here = Access::here(home, env, &issuing);
    let session = match SessionRef::parse(&format!("t3:{}", thread.id)) {
        Ok(session) => session,
        Err(error) => {
            tracing::warn!(event = "t3_thread_update_invalid_session", thread = %thread.id, %error);
            return;
        }
    };
    let projection = match get_thread_projection(here, Some(lease), &thread.id, TIMEOUT) {
        Ok(value) => value,
        Err(error) => {
            tracing::warn!(event = "t3_thread_update_projection_unread", thread = %thread.id, %error);
            return;
        }
    };

    if let Some(run_id) = thread.latest_run_id.as_deref().filter(|s| !s.is_empty()) {
        if last_run.len() >= MAX_TRACKED_THREADS && !last_run.contains_key(&thread.id) {
            last_run.clear();
        }
        last_run.insert(thread.id.clone(), run_id.to_owned());
    }

    if needs_quota {
        match crate::_t3_capacity::outcome(projection.clone(), &session) {
            Ok(Some(outcome))
                if matches!(outcome.result, CapacityResult::QuotaExhausted { .. }) =>
            {
                report(CapacityReport::Exhausted(&session, &outcome));
            }
            Ok(_) => {}
            Err(error) => {
                tracing::warn!(event = "t3_exhausted_run_unread", thread = %thread.id, %error);
            }
        }
    }

    match ended_turns_from_projection(&projection, &session) {
        Ok(turns) => {
            if reported_runs.len() >= MAX_TRACKED_THREADS && !reported_runs.contains_key(&thread.id)
            {
                reported_runs.clear();
            }
            let seen = reported_runs.entry(thread.id.clone()).or_default();
            for ended in turns {
                if seen.insert(ended.turn.as_str().to_owned()) {
                    report(CapacityReport::TurnEnded(&ended));
                }
            }
            if terminal_shell
                && let Some(run_id) = thread.latest_run_id.as_deref().filter(|s| !s.is_empty())
            {
                seen.insert(run_id.to_owned());
            }
        }
        Err(error) => {
            tracing::warn!(event = "t3_ended_turns_unread", thread = %thread.id, %error);
        }
    }
}

fn unavailable(cause: &'static str) -> RuntimeError {
    RuntimeError::Unavailable {
        cause: NativeCause::Refused { cause },
    }
}

impl CapacityWatch for Watch {
    fn watch(
        &mut self,
        home: &Home,
        report: &mut dyn FnMut(CapacityReport<'_>),
    ) -> Result<(), RuntimeError> {
        while !self.lease.is_shut_down() {
            if let Err(error) = self.read(home, report)
                && !self.lease.is_shut_down()
            {
                return Err(error);
            }
        }
        Ok(())
    }

    fn stopper(&self) -> Box<dyn Fn() + Send + Sync> {
        let lease = Arc::clone(&self.lease);
        Box::new(move || lease.shutdown())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ended_turns_extracts_runs_that_ran_and_ended_while_skipping_prestart_cancellations()
    -> Result<(), Box<dyn std::error::Error>> {
        let session = SessionRef::parse("t3:thread-1")?;
        let value = json!({
            "thread": {
                "id": "thread-1",
                "projectId": "proj-1",
                "lineage": {"parentThreadId": "root-1", "relationshipToParent": "fork"}
            },
            "runs": [
                {"id": "run-1", "ordinal": 1, "status": "completed", "startedAt": "2027-01-01T09:59:00Z", "completedAt": "2027-01-01T10:00:00Z"},
                {"id": "run-2", "ordinal": 2, "status": "cancelled", "startedAt": null, "completedAt": "2027-01-01T10:01:00Z"},
                {"id": "run-3", "ordinal": 3, "status": "interrupted", "startedAt": "2027-01-01T10:01:30Z", "completedAt": "2027-01-01T10:02:00Z"},
                {"id": "run-4", "ordinal": 4, "status": "failed", "startedAt": "2027-01-01T10:02:30Z", "completedAt": "2027-01-01T10:03:00Z"},
                {"id": "run-5", "ordinal": 5, "status": "cancelled", "startedAt": "2027-01-01T10:03:10Z", "completedAt": "2027-01-01T10:03:30Z"},
                {"id": "run-6", "ordinal": 6, "status": "running", "startedAt": "2027-01-01T10:04:00Z", "completedAt": null}
            ]
        });

        let turns = ended_turns_from_projection(&value, &session)?;
        assert_eq!(turns.len(), 4);
        assert_eq!(turns[0].turn.as_str(), "run-1");
        assert_eq!(turns[0].outcome, EndedTurnOutcome::Completed);
        assert!(!turns[0].delegated_child);
        assert_eq!(turns[1].turn.as_str(), "run-3");
        assert_eq!(turns[1].outcome, EndedTurnOutcome::Interrupted);
        assert_eq!(turns[2].turn.as_str(), "run-4");
        assert_eq!(turns[2].outcome, EndedTurnOutcome::Failed);
        assert_eq!(turns[2].project_id.as_deref(), Some("proj-1"));
        assert_eq!(turns[3].turn.as_str(), "run-5");
        assert_eq!(turns[3].outcome, EndedTurnOutcome::Interrupted);
        Ok(())
    }

    #[test]
    fn subagent_lineage_and_linked_delegated_from_both_mark_delegated_child()
    -> Result<(), Box<dyn std::error::Error>> {
        let session = SessionRef::parse("t3:child")?;
        let subagent = json!({
            "thread": {
                "id": "child",
                "projectId": "proj-1",
                "lineage": {"parentThreadId": "parent", "relationshipToParent": "subagent"}
            },
            "runs": [
                {"id": "run-1", "ordinal": 1, "status": "completed", "completedAt": "2027-01-01T10:00:00Z"}
            ]
        });
        assert!(ended_turns_from_projection(&subagent, &session)?[0].delegated_child);

        let remote_delegated = json!({
            "thread": {
                "id": "child",
                "projectId": "proj-1",
                "lineage": {"parentThreadId": null, "relationshipToParent": null},
                "delegatedFrom": {"environmentId": "env-home", "threadId": "parent"}
            },
            "runs": [
                {"id": "run-1", "ordinal": 1, "status": "completed", "completedAt": "2027-01-01T10:00:00Z"}
            ]
        });
        assert!(ended_turns_from_projection(&remote_delegated, &session)?[0].delegated_child);
        Ok(())
    }
}
