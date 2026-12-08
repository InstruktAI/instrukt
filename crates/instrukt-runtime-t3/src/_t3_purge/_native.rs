//! Read-only native loss-set and cleanup evidence for the qualified T3 boundary.
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use instrukt_core::state_db::rusqlite::{Connection, OptionalExtension, params, types::ValueRef};
use instrukt_core::{config::Env, home::Home, ids::SessionRef};
use instrukt_runtime::cold_text::ColdTextSource;
use instrukt_runtime::purge::{
    Cleanup, Deletion, ExecutionRevision, InventoryThread, LossKind, LossMember, LossSet,
    OutstandingCleanup, ParentDependency, PurgeCommandId, PurgeObservation, PurgeOutcome,
    PurgeSource, PurgeUnsupported, RealizationId,
};
use instrukt_runtime::{RuntimeError, cold_text::SourceError};
use jiff::Timestamp;
use serde_json::Value;

use crate::_projection::ThreadStatus;
use crate::{_t3_conversations, _t3_fingerprint::Fingerprint, _t3_home::T3Home, _t3_readiness};

const MAX_THREADS: usize = 100000;
const MAX_INVENTORY_BYTES: usize = 128 * 1024 * 1024;
const MAX_VALUE_BYTES: usize = 64 * 1024 * 1024;
const READ_BOUND: Duration = Duration::from_secs(20);
const DELETED_TITLE: &str = "Deleted thread";

const CONTENT_TABLES: &[&str] = &[
    "orchestration_v2_turn_item_positions",
    "orchestration_v2_projection_turn_items",
    "orchestration_v2_projection_messages",
    "orchestration_v2_projection_nodes",
    "orchestration_v2_projection_runs",
    "orchestration_v2_projection_subagents",
    "orchestration_v2_projection_context_handoffs",
    "orchestration_v2_projection_runtime_requests",
    "orchestration_v2_projection_plans",
    "mcp_app_model_context",
    "projection_thread_messages",
];

fn failed(error: impl std::fmt::Display) -> RuntimeError {
    RuntimeError::Failed {
        runtime: "t3".into(),
        operation: "purge observation".into(),
        detail: error.to_string(),
    }
}

fn shape(cause: &'static str) -> SourceError {
    SourceError::Shape(cause)
}

struct Thread {
    payload: Value,
    updated: Timestamp,
    deleted: bool,
}

fn inventory(db: &Connection) -> Result<BTreeMap<String, Thread>, SourceError> {
    let mut statement = db.prepare("SELECT thread_id,payload_json,updated_at,deleted_at IS NOT NULL FROM orchestration_v2_projection_threads ORDER BY thread_id LIMIT ?1")?;
    let mut rows = statement.query([(MAX_THREADS + 1) as i64])?;
    let mut threads = BTreeMap::new();
    let mut bytes = 0;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let raw: String = row.get(1)?;
        bytes += raw.len();
        if bytes > MAX_INVENTORY_BYTES || threads.len() >= MAX_THREADS {
            return Err(shape("purge inventory exceeds its read bound"));
        }
        let payload: Value = serde_json::from_str(&raw)?;
        if payload["id"] != id {
            return Err(shape("native thread identity mismatch"));
        }
        let updated: String = row.get(2)?;
        threads.insert(
            id,
            Thread {
                payload,
                updated: updated
                    .parse()
                    .map_err(|_| shape("invalid native activity timestamp"))?,
                deleted: row.get(3)?,
            },
        );
    }
    Ok(threads)
}

struct Transfer {
    source: String,
    target: String,
    kind: String,
    status: String,
}

fn transfers(db: &Connection) -> Result<Vec<Transfer>, SourceError> {
    let mut statement = db.prepare("SELECT source_thread_id,target_thread_id,type,status FROM orchestration_v2_projection_context_transfers ORDER BY context_transfer_id LIMIT ?1")?;
    let rows = statement
        .query_map([(MAX_THREADS + 1) as i64], |row| {
            Ok(Transfer {
                source: row.get(0)?,
                target: row.get(1)?,
                kind: row.get(2)?,
                status: row.get(3)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    if rows.len() > MAX_THREADS {
        return Err(shape("native dependency inventory exceeds its read bound"));
    }
    Ok(rows)
}

pub(super) fn admitted_inventory(
    home: &Home,
    env: &Env,
    roots: &[instrukt_runtime::Thread],
) -> Result<Vec<InventoryThread>, RuntimeError> {
    let deadline = Instant::now() + READ_BOUND;
    let location = T3Home::discover(home, env);
    let mut db = _t3_conversations::open(&location.database()).map_err(failed)?;
    let snapshot = db.transaction().map_err(failed)?;
    let threads = inventory(&snapshot).map_err(failed)?;
    let mut admitted = BTreeSet::new();
    let mut projects = BTreeSet::new();
    for root in roots {
        let project = root
            .project_id
            .as_deref()
            .ok_or_else(|| failed("listed thread has no project scope"))?;
        let thread = threads
            .get(root.session.id.as_str())
            .ok_or_else(|| failed("listed thread is no longer observable"))?;
        if thread.payload["projectId"].as_str() != Some(project) {
            return Err(failed("listed thread project changed"));
        }
        projects.insert(project.to_owned());
        admitted.insert(root.session.id.to_string());
    }
    loop {
        if Instant::now() >= deadline {
            return Err(failed("native inventory observation exceeded its deadline"));
        }
        let mut more = BTreeSet::new();
        for (id, thread) in &threads {
            if !thread.payload["projectId"]
                .as_str()
                .is_some_and(|project| projects.contains(project))
            {
                continue;
            }
            if !thread.deleted
                && thread.payload["lineage"]["parentThreadId"]
                    .as_str()
                    .is_some_and(|parent| admitted.contains(parent))
            {
                more.insert(id.clone());
            }
        }
        for id in &admitted {
            if let Some(ancestor) = threads.get(id).and_then(source)
                && threads.get(ancestor).is_some_and(|thread| {
                    thread.deleted
                        && thread.payload["projectId"]
                            .as_str()
                            .is_some_and(|project| projects.contains(project))
                })
            {
                more.insert(ancestor.to_owned());
            }
        }
        more.retain(|id| !admitted.contains(id));
        if more.is_empty() {
            break;
        }
        admitted.extend(more);
    }
    let activity = inventory_activity(&snapshot, &admitted, deadline).map_err(failed)?;
    admitted
        .into_iter()
        .map(|id| {
            let thread = threads
                .get(&id)
                .ok_or_else(|| failed("missing admitted native thread"))?;
            let opened = _t3_conversations::opened_at(&thread.payload)
                .map_err(|_| failed("invalid native opening activity"))?;
            let latest_activity = Some(
                [Some(thread.updated), activity.get(&id).copied(), opened]
                    .into_iter()
                    .flatten()
                    .max()
                    .ok_or_else(|| failed("missing native activity"))?,
            );
            let finished_at = if thread.payload["settledOverride"] == "settled" {
                thread.payload["settledAt"]
                    .as_str()
                    .and_then(|at| at.parse().ok())
            } else {
                None
            };
            Ok(InventoryThread {
                session: SessionRef::parse(&format!("t3:{id}")).map_err(failed)?,
                present: !thread.deleted,
                finished_at,
                latest_activity,
            })
        })
        .collect()
}

/// Ordering metadata from the same consumed timestamps as full observation,
/// read in one bounded scan per table without loading execution payloads.
fn inventory_activity(
    db: &Connection,
    admitted: &BTreeSet<String>,
    deadline: Instant,
) -> Result<BTreeMap<String, Timestamp>, SourceError> {
    let mut activity = BTreeMap::new();
    let tables = CONTENT_TABLES
        .iter()
        .map(|table| (*table, vec!["thread_id"], ""))
        .chain([
            ("orchestration_v2_projection_threads", vec!["thread_id"], ""),
            (
                "orchestration_events",
                vec!["stream_id"],
                " WHERE application_event_version=2 AND aggregate_kind='thread'",
            ),
            ("orchestration_v2_effect_outbox", vec!["thread_id"], ""),
            (
                "orchestration_v2_projection_context_transfers",
                vec!["source_thread_id", "target_thread_id"],
                "",
            ),
        ]);
    for (table, ids, filter) in tables {
        let definition = db.prepare(&format!("SELECT * FROM {table} LIMIT 0"))?;
        let times = definition
            .column_names()
            .filter(|name| {
                matches!(
                    *name,
                    "created_at" | "updated_at" | "completed_at" | "occurred_at"
                )
            })
            .map(str::to_owned)
            .collect::<Vec<_>>();
        drop(definition);
        if times.is_empty() {
            continue;
        }
        let fields = ids
            .iter()
            .copied()
            .chain(times.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(",");
        let mut statement = db.prepare(&format!("SELECT {fields} FROM {table}{filter}"))?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            if Instant::now() >= deadline {
                return Err(shape("native inventory activity exceeded its read bound"));
            }
            let mut latest = None;
            for index in ids.len()..ids.len() + times.len() {
                if let ValueRef::Text(raw) = row.get_ref(index)? {
                    let at: Timestamp = std::str::from_utf8(raw)
                        .ok()
                        .and_then(|text| text.parse().ok())
                        .ok_or_else(|| shape("invalid native activity timestamp"))?;
                    latest = Some(latest.map_or(at, |old: Timestamp| old.max(at)));
                }
            }
            if let Some(at) = latest {
                for index in 0..ids.len() {
                    if let Some(id) = row.get::<_, Option<String>>(index)?
                        && admitted.contains(&id)
                    {
                        activity
                            .entry(id)
                            .and_modify(|old: &mut Timestamp| *old = (*old).max(at))
                            .or_insert(at);
                    }
                }
            }
        }
    }
    Ok(activity)
}

fn source(thread: &Thread) -> Option<&str> {
    (thread.payload["forkedFrom"]["type"] == "run")
        .then(|| thread.payload["forkedFrom"]["threadId"].as_str())
        .flatten()
}

fn loss_set(
    root: &str,
    threads: &BTreeMap<String, Thread>,
    transfers: &[Transfer],
) -> Result<BTreeMap<String, LossKind>, SourceError> {
    let mut deleting = BTreeSet::from([root.to_owned()]);
    for transfer in transfers
        .iter()
        .filter(|t| t.source == root && t.kind == "fork")
    {
        let child = threads
            .get(&transfer.target)
            .ok_or_else(|| shape("unobservable native fork target"))?;
        if !child.deleted && child.payload["lineage"]["sideChat"] == true {
            deleting.insert(transfer.target.clone());
        }
    }
    let mut shown: BTreeSet<String> = threads
        .iter()
        .filter(|(id, t)| !t.deleted && !deleting.contains(*id))
        .map(|(id, _)| id.clone())
        .collect();
    for transfer in transfers
        .iter()
        .filter(|t| t.kind == "merge_back" && t.status == "pending")
    {
        if threads.get(&transfer.target).is_some_and(|t| !t.deleted)
            && !deleting.contains(&transfer.target)
        {
            shown.insert(transfer.source.clone());
        }
    }
    loop {
        let more: Vec<String> = shown
            .iter()
            .filter_map(|id| threads.get(id).and_then(source))
            .filter(|id| !shown.contains(*id))
            .map(str::to_owned)
            .collect();
        if more.is_empty() {
            break;
        }
        shown.extend(more);
    }
    let mut affected: BTreeMap<String, LossKind> = deleting
        .iter()
        .map(|id| (id.clone(), LossKind::ThreadDeletion))
        .collect();
    let mut pending: Vec<String> = deleting.into_iter().collect();
    while let Some(id) = pending.pop() {
        let thread = threads
            .get(&id)
            .ok_or_else(|| shape("unobservable native loss member"))?;
        if let Some(ancestor) = source(thread) {
            let ancestor_thread = threads
                .get(ancestor)
                .ok_or_else(|| shape("unobservable native fork source"))?;
            if ancestor_thread.deleted
                && !shown.contains(ancestor)
                && !affected.contains_key(ancestor)
            {
                affected.insert(ancestor.to_owned(), LossKind::ReleasedContent);
                pending.push(ancestor.to_owned());
            }
        }
    }
    Ok(affected)
}

fn any(db: &Connection, sql: &str, thread: &str) -> Result<bool, SourceError> {
    Ok(db.query_row(sql, [thread], |row| row.get(0))?)
}

fn quiet(db: &Connection, id: &str, thread: &Thread, now: Timestamp) -> Result<bool, SourceError> {
    let snoozed = thread
        .payload
        .get("snoozedUntil")
        .filter(|v| !v.is_null())
        .map(|value| {
            value
                .as_str()
                .and_then(|v| v.parse::<Timestamp>().ok())
                .is_none_or(|at| at > now)
        })
        .unwrap_or(false);
    Ok(!snoozed
        && !any(
            db,
            "SELECT EXISTS(SELECT 1 FROM orchestration_v2_projection_runs WHERE thread_id=?1 AND (status IS NULL OR status NOT IN ('completed','failed','interrupted','cancelled','rolled_back')))",
            id,
        )?
        && !any(
            db,
            "SELECT EXISTS(SELECT 1 FROM orchestration_v2_projection_runtime_requests WHERE thread_id=?1 AND status='pending')",
            id,
        )?
        && !any(
            db,
            "SELECT EXISTS(SELECT 1 FROM orchestration_v2_projection_subagents WHERE thread_id=?1 AND (status IS NULL OR status NOT IN ('completed','failed','interrupted','cancelled') OR (origin='app_owned' AND COALESCE(completion_delivery_state,'') NOT IN ('acknowledged','delivered','disposed'))))",
            id,
        )?
        && !any(
            db,
            "SELECT EXISTS(SELECT 1 FROM orchestration_v2_effect_outbox WHERE thread_id=?1 AND status IN ('pending','running') AND effect_type NOT IN ('thread-content.purge','thread-title.generate'))",
            id,
        )?)
}

pub(crate) fn execution(
    db: &Connection,
    id: &str,
    deadline: Instant,
) -> Result<(ExecutionRevision, Option<Timestamp>), SourceError> {
    let mut fingerprint = Fingerprint::default();
    let mut latest = None;
    let mut queries: Vec<(String, String)> = CONTENT_TABLES
        .iter()
        .map(|table| {
            (
                (*table).to_owned(),
                format!("SELECT rowid,* FROM {table} WHERE thread_id=?1 ORDER BY rowid"),
            )
        })
        .collect();
    queries.extend([
        ("thread".into(), "SELECT rowid,* FROM orchestration_v2_projection_threads WHERE thread_id=?1 ORDER BY rowid".into()),
        ("events".into(), "SELECT rowid,* FROM orchestration_events WHERE application_event_version=2 AND aggregate_kind='thread' AND stream_id=?1 ORDER BY sequence".into()),
        ("effects".into(), "SELECT rowid,* FROM orchestration_v2_effect_outbox WHERE thread_id=?1 ORDER BY rowid".into()),
        ("transfers".into(), "SELECT rowid,* FROM orchestration_v2_projection_context_transfers WHERE source_thread_id=?1 OR target_thread_id=?1 ORDER BY rowid".into()),
    ]);
    for (table, sql) in queries {
        fingerprint.add(&Fingerprint::record([ValueRef::Text(table.as_bytes())]));
        let mut statement = db.prepare(&sql)?;
        let columns: Vec<String> = statement.column_names().map(str::to_owned).collect();
        let mut rows = statement.query([id])?;
        while let Some(row) = rows.next()? {
            if Instant::now() >= deadline {
                return Err(shape("native execution observation exceeded its deadline"));
            }
            let mut values = Vec::with_capacity(columns.len());
            values.push(ValueRef::Text(table.as_bytes()));
            for (index, column) in columns.iter().enumerate() {
                let value = row.get_ref(index)?;
                if matches!(value, ValueRef::Text(bytes) | ValueRef::Blob(bytes) if bytes.len() > MAX_VALUE_BYTES)
                {
                    return Err(shape("native execution record exceeds its read bound"));
                }
                if matches!(
                    column.as_str(),
                    "created_at" | "updated_at" | "completed_at" | "occurred_at"
                ) && let ValueRef::Text(bytes) = value
                {
                    let at: Timestamp = std::str::from_utf8(bytes)
                        .ok()
                        .and_then(|text| text.parse().ok())
                        .ok_or_else(|| shape("invalid native execution timestamp"))?;
                    latest = Some(latest.map_or(at, |previous: Timestamp| previous.max(at)));
                }
                values.push(value);
            }
            fingerprint.add(&Fingerprint::record(values));
        }
    }
    Ok((
        ExecutionRevision::new(instrukt_runtime::reference(&serde_json::to_vec(
            &fingerprint,
        )?)),
        latest,
    ))
}

/// Tombstones need attribution, not the live family used to observe a loss set.
fn observe_deleted(
    home: &Home,
    env: &Env,
    target: &SessionRef,
    realization: &RealizationId,
) -> Result<Option<PurgeObservation>, RuntimeError> {
    let location = T3Home::discover(home, env);
    let before = _t3_conversations::incarnation(&location.database()).map_err(failed)?;
    let mut db = _t3_conversations::open(&location.database()).map_err(failed)?;
    let snapshot = db.transaction().map_err(failed)?;
    let present: Option<bool> = snapshot
        .query_row(
            "SELECT deleted_at IS NULL FROM orchestration_v2_projection_threads WHERE thread_id=?1",
            [target.id.as_str()],
            |row| row.get(0),
        )
        .optional()
        .map_err(failed)?;
    if present == Some(true) {
        return Ok(None);
    }
    let source = PurgeSource {
        source: _t3_conversations::T3Conversations::new(home, env)
            .identity()
            .to_owned(),
        incarnation: before.clone(),
        realization: realization.clone(),
    };
    let observation = deleted_target(&snapshot, target, &source).map_err(failed)?;
    if _t3_conversations::incarnation(&location.database()).map_err(failed)? != before {
        return Ok(Some(PurgeObservation::Unsupported(
            PurgeUnsupported::IncompleteLossSet,
        )));
    }
    Ok(Some(observation))
}

pub(super) fn observe(
    home: &Home,
    env: &Env,
    target: &SessionRef,
    now: Timestamp,
    realization: RealizationId,
) -> Result<PurgeObservation, RuntimeError> {
    if let Some(observation) = observe_deleted(home, env, target, &realization)? {
        return Ok(observation);
    }
    let family = _t3_readiness::get_thread_family(
        home,
        env,
        None,
        target.id.as_str(),
        _t3_readiness::TIMEOUT,
    )?;
    let location = T3Home::discover(home, env);
    let before = _t3_conversations::incarnation(&location.database()).map_err(failed)?;
    let mut db = _t3_conversations::open(&location.database()).map_err(failed)?;
    let snapshot = db.transaction().map_err(failed)?;
    let result = observe_snapshot(
        &snapshot,
        target,
        now,
        before.clone(),
        realization,
        _t3_conversations::T3Conversations::new(home, env)
            .identity()
            .to_owned(),
        &family,
    )
    .map_err(failed)?;
    if _t3_conversations::incarnation(&location.database()).map_err(failed)? != before {
        return Ok(PurgeObservation::Unsupported(
            PurgeUnsupported::IncompleteLossSet,
        ));
    }
    Ok(result)
}

fn observe_snapshot(
    db: &Connection,
    target: &SessionRef,
    now: Timestamp,
    incarnation: instrukt_runtime::cold_text::SourceIncarnation,
    realization: RealizationId,
    source: String,
    family: &Value,
) -> Result<PurgeObservation, SourceError> {
    let deadline = Instant::now() + READ_BOUND;
    let threads = inventory(db)?;
    if threads.get(target.id.as_str()).is_none_or(|t| t.deleted) {
        return deleted_target(
            db,
            target,
            &PurgeSource {
                source,
                incarnation,
                realization,
            },
        );
    }
    let affected = loss_set(target.id.as_str(), &threads, &transfers(db)?)?;
    let mut members = Vec::with_capacity(affected.len());
    for (id, kind) in affected {
        if Instant::now() >= deadline {
            return Err(shape("native loss-set observation exceeded its deadline"));
        }
        let thread = threads
            .get(&id)
            .ok_or_else(|| shape("missing native loss member"))?;
        let (execution, content_activity) = execution(db, &id, deadline)?;
        let (dialogue, provenance) = _t3_conversations::purge_dialogue(db, &id, &incarnation)?;
        let opened = _t3_conversations::opened_at(&thread.payload)
            .map_err(|_| shape("invalid native opening activity"))?;
        let latest_activity = Some(
            [Some(thread.updated), content_activity, opened]
                .into_iter()
                .flatten()
                .max()
                .ok_or_else(|| shape("missing native activity"))?,
        );
        let finished_at = if thread.payload["settledOverride"] == "settled" {
            thread.payload["settledAt"]
                .as_str()
                .and_then(|at| at.parse().ok())
        } else {
            None
        };
        let dependent = any(
            db,
            "SELECT EXISTS(SELECT 1 FROM orchestration_v2_projection_subagents AS task JOIN orchestration_v2_projection_threads AS parent ON parent.thread_id=task.thread_id WHERE task.child_thread_id=?1 AND task.status IN ('idle','pending','running','waiting') AND parent.deleted_at IS NULL)",
            &id,
        )?;
        let native_quiet = if kind == LossKind::ReleasedContent {
            Some(quiet(db, &id, thread, now)?)
        } else {
            family["threads"]
                .as_array()
                .and_then(|threads| threads.iter().find(|thread| thread["id"] == id))
                .and_then(|shell| shell_quiet(shell, now))
                .map(|observed| quiet(db, &id, thread, now).map(|native| native && observed))
                .transpose()?
        };
        members.push(LossMember {
            session: SessionRef::parse(&format!("t3:{id}"))
                .map_err(|_| shape("invalid native loss identity"))?,
            project_id: thread.payload["projectId"].as_str().map(str::to_owned),
            kind,
            finished_at,
            latest_activity,
            quiet: native_quiet,
            // T3's thread schema makes `pinnedAt` optional and nullable: an unset
            // key and null both mean unpinned, as T3 itself reads them.
            pinned: Some(!thread.payload["pinnedAt"].is_null()),
            parent_dependency: if dependent {
                ParentDependency::Required
            } else {
                ParentDependency::Independent
            },
            provenance,
            dialogue,
            execution,
        });
    }
    Ok(PurgeObservation::Observed(LossSet {
        root: target.clone(),
        source,
        incarnation,
        realization,
        members,
    }))
}

fn shell_quiet(shell: &Value, now: Timestamp) -> Option<bool> {
    let status = ThreadStatus::parse(shell["status"].as_str()?)?;
    let pending_request = shell.get("pendingRuntimeRequest")?;
    let background = match shell.get("pendingBackgroundTasks") {
        None => false,
        Some(tasks) => !tasks.as_array()?.is_empty(),
    };
    let snoozed = match shell.get("snoozedUntil").filter(|at| !at.is_null()) {
        None => false,
        Some(at) => at.as_str()?.parse::<Timestamp>().ok()? > now,
    };
    Some(
        matches!(
            status.state(),
            instrukt_runtime::SessionState::InputReady
                | instrukt_runtime::SessionState::EndedFailed
        ) && pending_request.is_null()
            && !background
            && !snoozed
            && shell.get("activityRunStatus").is_none_or(Value::is_null),
    )
}

fn content_absent(db: &Connection, id: &str) -> Result<bool, SourceError> {
    for table in CONTENT_TABLES {
        if any(
            db,
            &format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE thread_id=?1)"),
            id,
        )? {
            return Ok(false);
        }
    }
    let unsanitized: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM orchestration_events WHERE application_event_version=2 AND aggregate_kind='thread' AND stream_id=?1 AND event_type IN ('thread.created','thread.deleted') AND (json_extract(payload_json,'$.title') IS NOT ?2 OR json_type(payload_json,'$.guestShare') IS NOT NULL))",
        params![id, DELETED_TITLE], |row| row.get(0),
    )?;
    if unsanitized {
        return Ok(false);
    }
    Ok(!any(
        db,
        "SELECT EXISTS(SELECT 1 FROM orchestration_events WHERE application_event_version=2 AND aggregate_kind='thread' AND stream_id=?1 AND event_type NOT IN ('thread.created','thread.deleted') AND NOT(event_type='run.updated' AND json_extract(payload_json,'$.status')='running'))",
        id,
    )?)
}

fn receipt(
    db: &Connection,
    command: &PurgeCommandId,
    source: &PurgeSource,
) -> Result<PurgeOutcome, SourceError> {
    let row: Option<(String, String, String)> = db.query_row(
        "SELECT status,aggregate_id,command_type FROM orchestration_command_receipts WHERE command_id=?1",
        [command.as_str()], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).optional()?;
    let Some((status, root, kind)) = row else {
        return Ok(PurgeOutcome::Uncertain);
    };
    // T3 replays a rejected identity before inspecting its target or command type.
    if status == "rejected" {
        return Ok(PurgeOutcome::Rejected);
    }
    if status != "accepted" || kind != "thread.delete" {
        return Err(shape(
            "native receipt does not identify an accepted deletion",
        ));
    }
    let mut statement = db.prepare("SELECT DISTINCT stream_id FROM orchestration_events WHERE command_id=?1 AND application_event_version=2 AND aggregate_kind='thread' AND event_type='thread.deleted' ORDER BY stream_id LIMIT 129")?;
    let affected = statement
        .query_map([command.as_str()], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    if affected.is_empty() || affected.len() > 128 || !affected.contains(&root) {
        return Err(shape("native deletion attribution is incomplete"));
    }
    let (mut active, mut failed_cleanup, mut retained) = (false, false, false);
    for id in &affected {
        let raw: Option<String> = db.query_row("SELECT payload_json FROM orchestration_v2_projection_threads WHERE thread_id=?1 AND deleted_at IS NOT NULL", [id], |row| row.get(0)).optional()?;
        let Some(raw) = raw else {
            return Ok(PurgeOutcome::Accepted);
        };
        if raw.len() > MAX_VALUE_BYTES {
            return Err(shape("native deletion marker exceeds its read bound"));
        }
        let payload: Value = serde_json::from_str(&raw)?;
        active |= any(
            db,
            "SELECT EXISTS(SELECT 1 FROM orchestration_v2_effect_outbox WHERE thread_id=?1 AND status IN ('pending','running'))",
            id,
        )?;
        failed_cleanup |= any(
            db,
            "SELECT EXISTS(SELECT 1 FROM orchestration_v2_effect_outbox WHERE thread_id=?1 AND effect_type='thread-content.purge' AND status='failed')",
            id,
        )?;
        retained |= payload["title"] != DELETED_TITLE
            || !payload["guestShare"].is_null()
            || !content_absent(db, id)?;
    }
    Ok(PurgeOutcome::Deleted(Deletion {
        source: source.clone(),
        root: SessionRef::parse(&format!("t3:{root}"))
            .map_err(|_| shape("invalid native deletion root"))?,
        command: command.clone(),
        affected: affected
            .into_iter()
            .map(|id| {
                SessionRef::parse(&format!("t3:{id}"))
                    .map_err(|_| shape("invalid deleted identity"))
            })
            .collect::<Result<_, _>>()?,
        cleanup: cleanup_state(active, failed_cleanup, retained),
    }))
}

/// Any member's in-flight work keeps the whole deletion under backpressure,
/// even when a sibling's cleanup has failed.
fn cleanup_state(active: bool, failed: bool, retained: bool) -> Cleanup {
    if active {
        Cleanup::InProgress
    } else if failed {
        Cleanup::Failed
    } else if retained {
        Cleanup::Held
    } else {
        Cleanup::Completed
    }
}

fn deleted_target(
    db: &Connection,
    target: &SessionRef,
    source: &PurgeSource,
) -> Result<PurgeObservation, SourceError> {
    let command: Option<Option<String>> = db.query_row(
        "SELECT command_id FROM orchestration_events WHERE application_event_version=2 AND aggregate_kind='thread' AND stream_id=?1 AND event_type='thread.deleted' ORDER BY sequence LIMIT 1",
        [target.id.as_str()], |row| row.get(0),
    ).optional()?;
    let Some(command) = command.flatten() else {
        return Ok(PurgeObservation::ExternallyAbsent);
    };
    let command =
        PurgeCommandId::parse(command).map_err(|_| shape("invalid native command identity"))?;
    if !command.is_retention() {
        return Ok(PurgeObservation::ExternallyAbsent);
    }
    match receipt(db, &command, source)? {
        PurgeOutcome::Deleted(deletion) if deletion.affected.contains(target) => {
            Ok(PurgeObservation::Deleted(deletion))
        }
        _ => Err(shape(
            "native deleted target has no complete retention attribution",
        )),
    }
}

pub(super) fn submitted(
    home: &Home,
    env: &Env,
    command: &PurgeCommandId,
    observed: &LossSet,
) -> Result<PurgeOutcome, RuntimeError> {
    let location = T3Home::discover(home, env);
    let mut db = _t3_conversations::open(&location.database()).map_err(failed)?;
    let snapshot = db.transaction().map_err(failed)?;
    if _t3_conversations::incarnation(&location.database()).map_err(failed)? != observed.incarnation
    {
        return Ok(PurgeOutcome::Uncertain);
    }
    receipt(
        &snapshot,
        command,
        &PurgeSource {
            source: observed.source.clone(),
            incarnation: observed.incarnation.clone(),
            realization: observed.realization.clone(),
        },
    )
    .map_err(failed)
}

pub(super) fn outstanding(
    home: &Home,
    env: &Env,
    bound: usize,
    realization: RealizationId,
) -> Result<OutstandingCleanup, RuntimeError> {
    if bound == 0 || bound > 128 {
        return Err(failed("invalid cleanup read bound"));
    }
    let deadline = Instant::now() + READ_BOUND;
    let location = T3Home::discover(home, env);
    let before = _t3_conversations::incarnation(&location.database()).map_err(failed)?;
    let mut db = _t3_conversations::open(&location.database()).map_err(failed)?;
    let snapshot = db.transaction().map_err(failed)?;
    // Completed deletions stay in T3's record without consuming the read's
    // outstanding-work budget. All predicates address command-attributed members.
    let content = CONTENT_TABLES
        .iter()
        .map(|table| format!("EXISTS(SELECT 1 FROM {table} WHERE thread_id=e.stream_id)"))
        .collect::<Vec<_>>()
        .join(" OR ");
    let sql = format!(
        "SELECT r.command_id FROM orchestration_command_receipts r
         WHERE r.status='accepted' AND r.command_type='thread.delete' AND r.command_id LIKE ?1
         AND EXISTS (
           SELECT 1 FROM orchestration_events e
           LEFT JOIN orchestration_v2_projection_threads t ON t.thread_id=e.stream_id
           WHERE e.command_id=r.command_id AND e.application_event_version=2
           AND e.aggregate_kind='thread' AND e.event_type='thread.deleted'
           AND (
             t.thread_id IS NULL OR t.deleted_at IS NULL OR t.title IS NOT ?3
             OR json_type(t.payload_json,'$.guestShare') NOT IN ('null')
             OR EXISTS (
               SELECT 1 FROM orchestration_v2_effect_outbox WHERE thread_id=e.stream_id
               AND (status IN ('pending','running') OR (effect_type='thread-content.purge' AND status='failed'))
             )
             OR {content}
             OR EXISTS (
               SELECT 1 FROM orchestration_events c WHERE c.stream_id=e.stream_id
               AND c.application_event_version=2 AND c.aggregate_kind='thread'
               AND (
                 (c.event_type IN ('thread.created','thread.deleted')
                   AND (json_extract(c.payload_json,'$.title') IS NOT ?3 OR json_type(c.payload_json,'$.guestShare') IS NOT NULL))
                 OR (c.event_type NOT IN ('thread.created','thread.deleted')
                   AND NOT(c.event_type='run.updated' AND json_extract(c.payload_json,'$.status')='running'))
               )
             )
           )
         )
         ORDER BY r.command_id LIMIT ?2"
    );
    let mut statement = snapshot.prepare(&sql).map_err(failed)?;
    let mut rows = statement
        .query(params![
            format!("{}%", PurgeCommandId::RETENTION_PREFIX),
            (MAX_THREADS + 1) as i64,
            DELETED_TITLE
        ])
        .map_err(failed)?;
    let source = PurgeSource {
        source: _t3_conversations::T3Conversations::new(home, env)
            .identity()
            .to_owned(),
        incarnation: before.clone(),
        realization,
    };
    let mut result = OutstandingCleanup::empty(source.clone());
    let mut scanned = 0;
    while let Some(row) = rows.next().map_err(failed)? {
        scanned += 1;
        if scanned > MAX_THREADS || Instant::now() >= deadline {
            return Err(failed("cleanup counts exceeded their read bound"));
        }
        let command = PurgeCommandId::parse(row.get::<_, String>(0).map_err(failed)?)?;
        if !command.is_retention() {
            continue;
        }
        let PurgeOutcome::Deleted(deletion) =
            receipt(&snapshot, &command, &source).map_err(failed)?
        else {
            return Err(failed("cleanup count has incomplete deletion evidence"));
        };
        let count = match deletion.cleanup {
            Cleanup::Completed => continue,
            Cleanup::InProgress => {
                if result.in_progress.len() < bound {
                    result.in_progress.push(deletion);
                } else {
                    result.complete = false;
                }
                continue;
            }
            Cleanup::Held => &mut result.held,
            Cleanup::Failed => &mut result.failed,
        };
        count.count += 1;
        if count.sample.len() < bound.min(8) {
            count.sample.push(deletion);
        }
    }
    if _t3_conversations::incarnation(&location.database()).map_err(failed)? != before {
        return Err(failed("native source changed during cleanup observation"));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use instrukt_runtime::purge::LossKind;
    use serde_json::json;

    use super::{Thread, Transfer, loss_set, shell_quiet};

    #[test]
    fn in_flight_cleanup_wins_over_a_failed_sibling() {
        assert_eq!(
            super::cleanup_state(true, true, true),
            instrukt_runtime::purge::Cleanup::InProgress
        );
    }
    #[test]
    fn stopped_cleanup_failure_wins_over_dependency_held_content() {
        assert_eq!(
            super::cleanup_state(false, true, true),
            instrukt_runtime::purge::Cleanup::Failed
        );
    }
    #[test]
    fn retained_content_without_native_work_is_dependency_held() {
        assert_eq!(
            super::cleanup_state(false, false, true),
            instrukt_runtime::purge::Cleanup::Held
        );
    }
    #[test]
    fn no_retained_content_or_native_work_completes_cleanup() {
        assert_eq!(
            super::cleanup_state(false, false, false),
            instrukt_runtime::purge::Cleanup::Completed
        );
    }

    fn thread(deleted: bool, payload: serde_json::Value) -> Thread {
        Thread {
            deleted,
            payload,
            updated: "2026-01-01T00:00:00Z".parse().unwrap(),
        }
    }

    #[test]
    fn side_chats_and_released_source_ancestors_are_observed_together() {
        let threads = BTreeMap::from([
            (
                "root".into(),
                thread(
                    false,
                    json!({"forkedFrom":{"type":"run","threadId":"source"}}),
                ),
            ),
            ("source".into(), thread(true, json!({}))),
            (
                "side".into(),
                thread(false, json!({"lineage":{"sideChat":true}})),
            ),
        ]);
        let transfers = [Transfer {
            source: "root".into(),
            target: "side".into(),
            kind: "fork".into(),
            status: "completed".into(),
        }];
        let observed = loss_set("root", &threads, &transfers).unwrap();
        assert_eq!(observed.len(), 3);
        assert_eq!(observed.get("root"), Some(&LossKind::ThreadDeletion));
        assert_eq!(observed.get("side"), Some(&LossKind::ThreadDeletion));
        assert_eq!(observed.get("source"), Some(&LossKind::ReleasedContent));
    }

    #[test]
    fn a_live_fork_keeps_its_deleted_source_out_of_the_loss_set() {
        let fork = json!({"forkedFrom":{"type":"run","threadId":"source"}});
        let threads = BTreeMap::from([
            ("root".into(), thread(false, fork.clone())),
            ("other".into(), thread(false, fork)),
            ("source".into(), thread(true, json!({}))),
        ]);
        let observed = loss_set("root", &threads, &[]).unwrap();
        assert!(!observed.contains_key("source"));
    }

    #[test]
    fn a_pending_merge_back_preserves_its_deleted_source() {
        let threads = BTreeMap::from([
            (
                "root".into(),
                thread(
                    false,
                    json!({"forkedFrom":{"type":"run","threadId":"source"}}),
                ),
            ),
            ("target".into(), thread(false, json!({}))),
            ("source".into(), thread(true, json!({}))),
        ]);
        let transfers = [Transfer {
            source: "source".into(),
            target: "target".into(),
            kind: "merge_back".into(),
            status: "pending".into(),
        }];
        assert!(
            !loss_set("root", &threads, &transfers)
                .unwrap()
                .contains_key("source")
        );
    }

    #[test]
    fn native_background_work_prevents_quiet() {
        let shell = json!({"status":"idle", "pendingRuntimeRequest":null, "pendingBackgroundTasks":[{"kind":"subagent","taskId":"task"}]});
        assert_eq!(
            shell_quiet(&shell, "2026-01-01T00:00:00Z".parse().unwrap()),
            Some(false)
        );
    }

    #[test]
    fn an_incomplete_shell_does_not_establish_quiet() {
        assert_eq!(
            shell_quiet(
                &json!({"status":"idle"}),
                "2026-01-01T00:00:00Z".parse().unwrap()
            ),
            None
        );
    }
}
