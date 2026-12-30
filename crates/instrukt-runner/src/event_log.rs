//! The event log in the state database (`runner` domain, "Domain events
//! emitted" and "Domain events consumed"; `event-activation`, "Delivery and
//! restart boundary"; `state-database`, `events`, `event_coordinates`).
//!
//! Stable occurrence identity and publication obligations are separate from local
//! sequence and stream coordinates. Work appends inside its source transaction.

use jiff::Timestamp;

use instrukt_core::ids::ProjectSlug;
use instrukt_core::state_db::rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::events::{
    AppendOutcome, EmissionContext, Event, EventEnvelope, EventHome, EventHomeOwner, EventLog,
    EventLogError, EventRef,
};
use crate::state::{self, RunnerState, StateError};
use crate::transport::{EventScope, TransportCoordinate};

/// A wake-up publishes a bounded batch from each scope independently.
const PUBLICATION_BATCH_SIZE: u64 = 50;

/// The event log of one home, stamping what it records at `now`.
#[derive(Debug, Clone)]
pub struct DbEventLog {
    state: RunnerState,
    now: Timestamp,
}

impl DbEventLog {
    pub fn new(state: RunnerState, now: Timestamp) -> Self {
        Self { state, now }
    }

    /// The time this log stamps what it records.
    pub fn now(&self) -> Timestamp {
        self.now
    }

    /// Appends `event` in a transaction of its own.
    pub fn log(&self, event: &Event) -> Result<AppendOutcome, EventLogError> {
        self.state.write(|tx| self.append(tx, event))
    }

    /// Lock-free check whether `event`'s effective occurrence is already in the
    /// log, so idle rounds can avoid taking the writer lock.
    pub fn is_logged(&self, event: &Event) -> Result<bool, EventLogError> {
        let found = self.state.read(|conn, path| {
            let sql = state::sql(path);
            let key = effective_occurrence_id(conn, event)?;
            let known: Option<u64> = conn
                .query_row(
                    "SELECT seq FROM events WHERE idempotency_key = ?1",
                    params![key],
                    |row| row.get(0),
                )
                .optional()
                .map_err(&sql)?;
            Ok(known.is_some())
        })?;
        Ok(found.unwrap_or(false))
    }
}

/// One committed source fact still awaiting stream acceptance.
pub struct PendingPublication {
    pub scope: EventScope,
    pub envelope: EventEnvelope,
}

impl DbEventLog {
    /// Oldest unconfirmed facts, bounded independently for each publication scope.
    pub fn unconfirmed(&self) -> Result<Vec<PendingPublication>, EventLogError> {
        Ok(self.state.read(|conn, path| {
            let mut statement = conn.prepare("SELECT envelope FROM events WHERE publication_state = 'pending' AND publication_scope = ?1 ORDER BY seq LIMIT ?2").map_err(state::sql(path))?;
            let mut pending = Vec::new();
            for scope in [EventScope::Local, EventScope::Cluster] {
                let envelopes = statement.query_map(params![scope.as_str(), PUBLICATION_BATCH_SIZE], |row| row.get::<_, String>(0)).map_err(state::sql(path))?.collect::<Result<Vec<_>, _>>().map_err(state::sql(path))?;
                for envelope in envelopes {
                    pending.push(PendingPublication { scope, envelope: EventEnvelope::decode(&envelope).map_err(|error| state::invalid(path, error))? });
                }
            }
            Ok(pending)
        })?.unwrap_or_default())
    }

    pub fn confirm(&self, id: &str, coordinate: &TransportCoordinate) -> Result<(), EventLogError> {
        self.state.write(|tx| {
            let path = state::db_path(tx);
            tx.execute("INSERT OR IGNORE INTO event_coordinates (source, stream, entry_id, seq) SELECT ?1, ?2, ?3, seq FROM events WHERE id = ?4", params![coordinate.source, coordinate.stream, coordinate.entry_id, id]).map_err(state::sql(&path))?;
            tx.execute("UPDATE events SET publication_state = 'confirmed', publication_failure = NULL WHERE id = ?1", [id]).map_err(state::sql(&path))?;
            Ok(())
        })
    }

    pub fn publication_failed(&self, id: &str, failure: &str) -> Result<(), EventLogError> {
        self.state.write(|tx| {
            let path = state::db_path(tx);
            tx.execute("UPDATE events SET publication_failure = ?2 WHERE id = ?1 AND publication_state = 'pending'", params![id, failure]).map_err(state::sql(&path))?;
            Ok(())
        })
    }
}

/// Loads one recorded event envelope from `state/instrukt.db` by its exact
/// occurrence `id` (read-only, takes no writer lock).
pub fn load_event_by_id(
    home: &instrukt_core::home::Home,
    event_id: &str,
) -> Result<Option<EventEnvelope>, StateError> {
    let state = RunnerState::new(home);
    let found = state.read(|conn, path| {
        let raw: Option<String> = conn
            .query_row(
                "SELECT envelope FROM events WHERE id = ?1",
                params![event_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(state::sql(path))?;
        match raw {
            Some(text) => EventEnvelope::decode(&text)
                .map(Some)
                .map_err(|error| state::invalid(path, error)),
            None => Ok(None),
        }
    })?;
    Ok(found.flatten())
}

/// Keeps a received `event` and its `coordinate` in the log, once: an event
/// already logged keeps its row and gains the coordinate. Returns its `seq`.
pub(crate) fn materialize(
    state: &RunnerState,
    event: &EventEnvelope,
    coordinate: &TransportCoordinate,
    now: Timestamp,
) -> Result<u64, StateError> {
    state.write(|tx| {
        let path = state::db_path(tx);
        let project = match &event.home { EventHome::Project(slug) => Some(slug.as_str()), _ => None };
        let envelope = event.encode().map_err(|e| state::invalid(&path, e))?;
        tx.execute("INSERT OR IGNORE INTO events (id, name, project, payload, envelope, logged_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)", params![event.id, event.event_type, project, serde_json::Value::Object(event.data.clone()).to_string(), envelope, now.to_string()]).map_err(state::sql(&path))?;
        let seq: u64 = tx.query_row("SELECT seq FROM events WHERE id = ?1", [&event.id], |row| row.get(0)).map_err(state::sql(&path))?;
        tx.execute("INSERT OR IGNORE INTO event_coordinates (source, stream, entry_id, seq) VALUES (?1, ?2, ?3, ?4)", params![coordinate.source, coordinate.stream, coordinate.entry_id, seq]).map_err(state::sql(&path))?;
        Ok(seq)
    })
}

/// Records `event`, emitted on this computer, as a fact pending publication
/// to `scope`, once by its occurrence ID inside an existing write transaction.
pub fn record_on(
    tx: &Transaction<'_>,
    event: &EventEnvelope,
    scope: EventScope,
    now: Timestamp,
) -> Result<AppendOutcome, StateError> {
    let path = state::db_path(tx);
    let project = match &event.home {
        EventHome::Project(slug) => Some(slug.as_str()),
        _ => None,
    };
    let envelope = event.encode().map_err(|e| state::invalid(&path, e))?;
    let changed = tx
        .execute(
            "INSERT OR IGNORE INTO events (seq, id, name, project, payload, envelope, idempotency_key, logged_at, publication_scope, publication_state)
             VALUES ((SELECT COALESCE(MAX(seq), 0) + 1 FROM events), ?1, ?2, ?3, ?4, ?5, ?1, ?6, ?7, 'pending')",
            params![
                event.id,
                event.event_type,
                project,
                serde_json::Value::Object(event.data.clone()).to_string(),
                envelope,
                now.to_string(),
                scope.as_str()
            ],
        )
        .map_err(state::sql(&path))?;
    Ok(if changed > 0 {
        AppendOutcome::Appended
    } else {
        AppendOutcome::AlreadyLogged
    })
}

/// Records `event`, emitted on this computer, as a local-scope fact pending
/// publication inside an existing write transaction.
pub fn record_local_on(
    tx: &Transaction<'_>,
    event: &EventEnvelope,
    now: Timestamp,
) -> Result<AppendOutcome, StateError> {
    record_on(tx, event, EventScope::Local, now)
}

/// Records `event`, emitted on this computer, as a fact pending publication
/// to `scope`, once by its occurrence ID; the publication round publishes it
/// until it is accepted.
pub(crate) fn record(
    state: &RunnerState,
    event: &EventEnvelope,
    scope: EventScope,
    now: Timestamp,
) -> Result<(), StateError> {
    state
        .write(|tx| record_on(tx, event, scope, now))
        .map(|_| ())
}

/// Either form of operator attention suppresses an automatic repeat for this run.
pub(crate) fn has_operator_alert_for_run(
    tx: &Connection,
    session: &instrukt_core::ids::SessionRef,
    run_id: &str,
) -> Result<bool, StateError> {
    let path = state::db_path(tx);
    let found: Option<u64> = tx
        .query_row(
            "SELECT seq FROM events
             WHERE name IN (?1, ?2)
               AND json_extract(payload, '$.session') = ?3
               AND json_extract(payload, '$.run_id') = ?4
             LIMIT 1",
            params![
                crate::events::OperatorAttentionNeeded::EVENT_TYPE,
                crate::events::OperatorAttentionRequested::EVENT_TYPE,
                session.to_string(),
                run_id
            ],
            |row| row.get(0),
        )
        .optional()
        .map_err(state::sql(&path))?;
    Ok(found.is_some())
}

/// The newest locally emitted standing of one maintenance-attention family
/// for a single subject, derived from the event log without `writer.lock`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LastStanding {
    NotStuck {
        last_id: Option<String>,
    },
    Stuck {
        stalled_id: String,
        stuck_state: String,
    },
}

/// Reads the newest matching `stalled` or `recovered` fact of one upkeep family
/// emitted by `local_machine_id` for `expected_subject`. Issues two indexed
/// `ORDER BY seq DESC LIMIT 1` seeks over `events_name_project` (whose rowid
/// suffix is `seq`), stepping backward via `AND seq < ?` only if a row for
/// another source or subject is encountered.
pub fn latest_upkeep_standing(
    state: &RunnerState,
    stalled_type: &str,
    recovered_type: &str,
    project: Option<&ProjectSlug>,
    local_machine_id: &str,
    expected_subject: &EventRef,
) -> Result<LastStanding, StateError> {
    let found = state.read(|conn, path| {
        let stalled = find_latest_matching(
            conn,
            path,
            stalled_type,
            project,
            local_machine_id,
            expected_subject,
        )?;
        let recovered = find_latest_matching(
            conn,
            path,
            recovered_type,
            project,
            local_machine_id,
            expected_subject,
        )?;
        match (stalled, recovered) {
            (None, None) => Ok(LastStanding::NotStuck { last_id: None }),
            (None, Some((_, rec))) => Ok(LastStanding::NotStuck {
                last_id: Some(rec.id),
            }),
            (Some((s_seq, _)), Some((r_seq, rec))) if r_seq > s_seq => Ok(LastStanding::NotStuck {
                last_id: Some(rec.id),
            }),
            (Some((_, stalled_env)), _) => {
                let stuck_state = stalled_env
                    .data
                    .get("stuck_state")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| {
                        state::invalid(
                            path,
                            format!("upkeep event {} missing string stuck_state", stalled_env.id),
                        )
                    })?
                    .to_owned();
                Ok(LastStanding::Stuck {
                    stalled_id: stalled_env.id,
                    stuck_state,
                })
            }
        }
    })?;
    Ok(found.unwrap_or(LastStanding::NotStuck { last_id: None }))
}

/// Reads the newest matching `stalled` envelope of one upkeep family emitted by
/// `local_machine_id` for `expected_subject`, without taking `writer.lock`.
pub fn latest_local_upkeep_stalled(
    state: &RunnerState,
    stalled_type: &str,
    project: Option<&ProjectSlug>,
    local_machine_id: &str,
    expected_subject: &EventRef,
) -> Result<Option<EventEnvelope>, StateError> {
    let found = state.read(|conn, path| {
        find_latest_matching(
            conn,
            path,
            stalled_type,
            project,
            local_machine_id,
            expected_subject,
        )
    })?;
    Ok(found.flatten().map(|(_, envelope)| envelope))
}

fn find_latest_matching(
    conn: &Connection,
    path: &std::path::Path,
    event_type: &str,
    project: Option<&ProjectSlug>,
    local_machine_id: &str,
    expected_subject: &EventRef,
) -> Result<Option<(u64, EventEnvelope)>, StateError> {
    let sql = state::sql(path);
    let mut before_seq: Option<u64> = None;
    loop {
        let row: Option<(u64, String)> = match (project, before_seq) {
            (Some(slug), None) => conn
                .query_row(
                    "SELECT seq, envelope FROM events
                     WHERE name = ?1 AND project = ?2
                     ORDER BY seq DESC
                     LIMIT 1",
                    params![event_type, slug.as_str()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(&sql)?,
            (Some(slug), Some(cursor)) => conn
                .query_row(
                    "SELECT seq, envelope FROM events
                     WHERE name = ?1 AND project = ?2 AND seq < ?3
                     ORDER BY seq DESC
                     LIMIT 1",
                    params![event_type, slug.as_str(), cursor],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(&sql)?,
            (None, None) => conn
                .query_row(
                    "SELECT seq, envelope FROM events
                     WHERE name = ?1 AND project IS NULL
                     ORDER BY seq DESC
                     LIMIT 1",
                    params![event_type],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(&sql)?,
            (None, Some(cursor)) => conn
                .query_row(
                    "SELECT seq, envelope FROM events
                     WHERE name = ?1 AND project IS NULL AND seq < ?2
                     ORDER BY seq DESC
                     LIMIT 1",
                    params![event_type, cursor],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(&sql)?,
        };
        let Some((seq, raw)) = row else {
            return Ok(None);
        };
        let envelope = EventEnvelope::decode(&raw).map_err(|error| state::invalid(path, error))?;
        if envelope.source == local_machine_id && &envelope.subject == expected_subject {
            return Ok(Some((seq, envelope)));
        }
        before_seq = Some(seq);
    }
}

impl EventLog for DbEventLog {
    fn append(&self, tx: &Transaction<'_>, event: &Event) -> Result<AppendOutcome, EventLogError> {
        let context = EmissionContext {
            source: instrukt_core::machine::machine_id(self.state.home())?.to_string(),
            time: self.now,
            project_owner: EventHomeOwner::Unresolved,
            caller_session: None,
        };
        append(tx, event, &context)
    }
}

/// Computes the effective occurrence ID for `event` against committed log
/// history in `tx`.
///
/// For `runner.ci_completed`, if a `runner.candidate_held` event already exists
/// for the same `(project, candidate)` (e.g., an owner gate engaged after an
/// earlier green report), scoping the occurrence ID to that hold event's stable
/// ID ensures releasing the hold emits a fresh `runner.ci_completed` once while
/// remaining idempotent across subsequent ticks and cluster machines
/// (`integration-gate`, "A revised or owner-gated head").
fn effective_occurrence_id(tx: &Connection, event: &Event) -> Result<String, StateError> {
    if let Event::CiCompleted {
        project,
        candidate,
        result,
    } = event
    {
        let path = state::db_path(tx);
        let latest_hold_id: Option<String> = tx
            .query_row(
                "SELECT id FROM events
                 WHERE project = ?1 AND name = ?2
                   AND json_extract(payload, '$.candidate') = ?3
                 ORDER BY seq DESC
                 LIMIT 1",
                params![project.as_str(), Event::CANDIDATE_HELD, candidate.as_str()],
                |row| row.get(0),
            )
            .optional()
            .map_err(state::sql(&path))?;
        if let Some(hold_id) = latest_hold_id {
            return Ok(crate::events::occurrence_id(&[
                event.name(),
                project.as_str(),
                candidate.as_str(),
                result.as_str(),
                "after-hold",
                &hold_id,
            ]));
        }
    }
    Ok(event.occurrence_id())
}

/// Appends `event` inside `tx`, unless an equal event is already logged.
pub(crate) fn append(
    tx: &Connection,
    event: &Event,
    context: &EmissionContext,
) -> Result<AppendOutcome, EventLogError> {
    let path = state::db_path(tx);
    let sql = state::sql(&path);
    let key = effective_occurrence_id(tx, event)?;
    let known: Option<u64> = tx
        .query_row(
            "SELECT seq FROM events WHERE idempotency_key = ?1",
            params![key],
            |row| row.get(0),
        )
        .optional()
        .map_err(&sql)?;
    if known.is_some() {
        tracing::debug!(event = "runner_event_already_logged", name = event.name(), project = %event.project());
        return Ok(AppendOutcome::AlreadyLogged);
    }
    let seq: u64 = tx
        .query_row("SELECT COALESCE(MAX(seq), 0) + 1 FROM events", [], |row| {
            row.get(0)
        })
        .map_err(&sql)?;
    let envelope = event.envelope_with_id(context, key.clone())?.encode()?;
    tx.execute(
        "INSERT INTO events (seq, id, name, project, payload, envelope, idempotency_key, logged_at, publication_scope, publication_state)
         VALUES (?1, ?5, ?2, ?3, ?4, ?7, ?5, ?6, 'local', 'pending')",
        params![
            seq,
            event.name(),
            event.project().as_str(),
            payload_of(&path, event)?,
            key,
            context.time.to_string(),
            envelope
        ],
    )
    .map_err(&sql)?;
    tracing::info!(event = "runner_event_logged", name = event.name(), project = %event.project(), seq);
    Ok(AppendOutcome::Appended)
}

/// The event's fields without its vocabulary name.
fn payload_of(path: &std::path::Path, event: &Event) -> Result<String, StateError> {
    let mut value = serde_json::to_value(event).map_err(|e| state::invalid(path, e))?;
    if let Some(object) = value.as_object_mut() {
        object.remove("event");
    }
    Ok(value.to_string())
}
