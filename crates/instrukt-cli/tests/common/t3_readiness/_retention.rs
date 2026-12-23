//! Provider-free retention controls for the real-release comparison.
use super::{now, record, save_thread_json};
use serde_json::{Value, json};
use std::path::Path;

pub(super) fn family(dir: &Path, id: &str) -> Value {
    let state = dir.parent().unwrap().join("t3-state");
    if state.join("down").exists() {
        return json!({"_tag":"Failure","cause":[{"_tag":"Fail","error":{"detail":"connect ECONNREFUSED 127.0.0.1:3773"}}]});
    }
    if state.join("show-failure").exists() || state.join("family-failure").exists() {
        return json!({"_tag":"Failure","cause":[{"_tag":"Fail","error":{"detail":"thread family unavailable"}}]});
    }
    if let Ok(malformed) = std::fs::read_to_string(state.join("family-malformed")) {
        return serde_json::from_str(&malformed)
            .unwrap_or_else(|_| json!({"_tag":"Success","value":{}}));
    }
    continue_in_missing_worktree(&state, id);
    let hide_project_id = state.join("hide-project-id").exists();
    let raw = std::fs::read(state.join(format!("{id}.json")))
        .or_else(|_| std::fs::read(state.join(format!("{id}.deleted"))));
    let mut threads = Vec::new();
    let mut busy_target: Option<Value> = None;
    if let Ok(raw) = raw {
        let target: Value = serde_json::from_slice(&raw).unwrap();
        let root = target["lineage"]["rootThreadId"].as_str().unwrap_or(id);
        for entry in std::fs::read_dir(&state).unwrap() {
            let file = entry.unwrap().path();
            if file.extension().is_none_or(|extension| extension != "json") {
                continue;
            }
            let raw: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
            let member = raw["threadId"].as_str().unwrap().to_owned();
            if raw["lineage"]["rootThreadId"].as_str().unwrap_or(&member) != root {
                continue;
            }
            let pending_count = raw["pendingRequestCount"].as_u64().unwrap_or(0);
            let mut shell = raw.clone();
            if let Some(obj) = shell.as_object_mut() {
                obj.remove("messages");
                obj.remove("checkout");
                obj.remove("threadId");
                obj.remove("pendingRequestCount");
                obj.insert("id".into(), json!(member));
                if hide_project_id {
                    obj.remove("projectId");
                }
                obj.entry("status").or_insert_with(|| json!("idle"));
                obj.entry("activityRunStatus").or_insert(Value::Null);
                obj.entry("pendingBackgroundTasks")
                    .or_insert_with(|| json!([]));
                obj.entry("blockedOnThreadWait")
                    .or_insert_with(|| json!(false));
                let status_str = obj.get("status").and_then(Value::as_str).unwrap_or("idle");
                if matches!(
                    status_str,
                    "idle"
                        | "completed"
                        | "stopped"
                        | "failed"
                        | "interrupted"
                        | "cancelled"
                        | "rolled_back"
                ) {
                    obj.insert("activeRunId".into(), Value::Null);
                }
                if obj.get("archived") == Some(&json!(true))
                    && obj.get("archivedAt").is_none_or(Value::is_null)
                {
                    obj.insert("archivedAt".into(), json!("2026-11-06T10:05:00Z"));
                }
                obj.insert(
                    "pendingRuntimeRequest".into(),
                    if pending_count > 0 {
                        json!({"status": "pending"})
                    } else {
                        Value::Null
                    },
                );
            }
            if member == id {
                busy_target = Some(raw);
            }
            threads.push(shell);
        }
    }
    if state.join("busy-after-idle-read").exists()
        && let Some(mut raw) = busy_target
    {
        let counter_path = state.join("asap-checks");
        let count: u64 = std::fs::read_to_string(&counter_path)
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0)
            + 1;
        std::fs::write(&counter_path, count.to_string()).unwrap();
        if count >= 2 {
            raw["status"] = json!("running");
            if let Some(latest) = raw.get("latestRunId").cloned() {
                raw["activeRunId"] = latest;
            }
            save_thread_json(&state, id, &raw);
            let _ = std::fs::remove_file(state.join("busy-after-idle-read"));
            let _ = std::fs::remove_file(&counter_path);
        }
    }
    if state.join(format!("{id}.preparing")).exists() {
        let _ = std::fs::write(state.join(format!("{id}.read-while-preparing")), "");
    }
    json!({"_tag":"Success","value":{"snapshotSequence":super::_quota::head(&state),"threads":threads}})
}

/// While `<id>.continue` exists, the person continues thread `id` as soon as
/// its worktree is gone: T3 recreates that worktree at its recorded path on the
/// thread's branch and runs the turn, or fails the turn when git refuses.
fn continue_in_missing_worktree(state: &Path, id: &str) {
    let continued = state.join(format!("{id}.continue"));
    if !continued.exists() {
        return;
    }
    let file = state.join(format!("{id}.json"));
    let mut thread: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    let worktree = thread["worktreePath"].as_str().unwrap().to_owned();
    if Path::new(&worktree).exists() {
        return;
    }
    let checkout = Path::new(thread["checkout"].as_str().unwrap()).to_owned();
    let branch = thread["branch"].as_str().unwrap().to_owned();
    let added = instrukt_test_support::repo::git(
        &checkout,
        ["worktree", "add", "--quiet", &worktree, &branch],
    );
    thread["status"] = json!(if added.is_ok() { "running" } else { "failed" });
    save_thread_json(state, id, &thread);
    std::fs::remove_file(continued).unwrap();
}

/// Provider-free deletion fixture. Native asynchronous scheduling is exercised
/// by the real worker; this fake commits its cleanup synchronously.
pub(super) fn delete(dir: &Path, payload: &Value) -> Value {
    use instrukt_core::state_db::rusqlite::OptionalExtension as _;
    let refused = || json!({"_tag":"Failure","cause":[{"_tag":"Fail","error":{"detail":"invalid thread.delete request"}}]});
    let (Some(command), Some(thread)) = (
        payload["commandId"]
            .as_str()
            .filter(|value| !value.is_empty()),
        payload["threadId"]
            .as_str()
            .filter(|value| !value.is_empty()),
    ) else {
        return refused();
    };
    let environment: std::collections::BTreeMap<String, String> =
        serde_json::from_slice(&std::fs::read(dir.join("fixture-environment.json")).unwrap())
            .unwrap();
    let state = dir.parent().unwrap().join("t3-state");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(state.join("state.lock"))
        .unwrap();
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive).unwrap();
    let mut db = instrukt_core::state_db::rusqlite::Connection::open(
        Path::new(&environment["T3CODE_HOME"]).join("userdata/statev2.sqlite"),
    )
    .unwrap();
    let transaction = db.transaction().unwrap();
    let receipt: Option<(String,String,String)> = transaction.query_row(
        "SELECT aggregate_id,command_type,status FROM orchestration_command_receipts WHERE command_id=?1",
        [command], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?)),
    ).optional().unwrap();
    if let Some((root, kind, status)) = receipt {
        if status == "rejected" {
            return refused();
        }
        assert_eq!((root.as_str(), kind.as_str()), (thread, "thread.delete"));
        return json!({"_tag":"Success","value":{"sequence":1}});
    }
    let file = state.join(format!("{thread}.json"));
    if !file.exists() {
        transaction.execute("INSERT INTO orchestration_command_receipts VALUES (?1,'thread',?2,'thread.delete','rejected')",[command,thread]).unwrap();
        transaction.commit().unwrap();
        return refused();
    }
    let native: std::collections::BTreeMap<String, Value> = transaction
        .prepare("SELECT thread_id,payload_json FROM orchestration_v2_projection_threads")
        .unwrap()
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .unwrap()
        .map(|row| {
            let (id, raw) = row.unwrap();
            (id, serde_json::from_str(&raw).unwrap())
        })
        .collect();
    let mut deleting = std::collections::BTreeSet::from([thread.to_owned()]);
    let side_ids:Vec<String>=transaction.prepare("SELECT target_thread_id FROM orchestration_v2_projection_context_transfers WHERE source_thread_id=?1 AND type='fork'").unwrap()
        .query_map([thread],|row|row.get(0)).unwrap().collect::<Result<_,_>>().unwrap();
    for id in side_ids {
        if native[&id]["lineage"]["sideChat"] == true && native[&id]["deletedAt"].is_null() {
            deleting.insert(id);
        }
    }
    let source = |value: &Value| {
        (value["forkedFrom"]["type"] == "run")
            .then(|| value["forkedFrom"]["threadId"].as_str().unwrap().to_owned())
    };
    let mut shown: std::collections::BTreeSet<String> = native
        .iter()
        .filter(|(id, value)| value["deletedAt"].is_null() && !deleting.contains(*id))
        .map(|(id, _)| id.clone())
        .collect();
    loop {
        let ancestors: Vec<_> = shown.iter().filter_map(|id| source(&native[id])).collect();
        let mut added = false;
        for ancestor in ancestors {
            added |= shown.insert(ancestor);
        }
        if !added {
            break;
        }
    }
    let mut candidates = deleting.clone();
    loop {
        let ancestors: Vec<_> = candidates
            .iter()
            .filter_map(|id| source(&native[id]))
            .filter(|id| !native[id]["deletedAt"].is_null() || deleting.contains(id))
            .collect();
        let mut added = false;
        for ancestor in ancestors {
            added |= candidates.insert(ancestor);
        }
        if !added {
            break;
        }
    }
    for id in &deleting {
        transaction.execute("UPDATE orchestration_v2_projection_threads SET deleted_at=?2,payload_json=json_set(payload_json,'$.deletedAt',?2) WHERE thread_id=?1",[id,&now(dir).to_string()]).unwrap();
    }
    for id in &deleting {
        transaction.execute("INSERT INTO orchestration_events(application_event_version,aggregate_kind,stream_id,event_type,payload_json,command_id) VALUES(2,'thread',?1,'thread.deleted',?2,?3)",[id,&native[id].to_string(),command]).unwrap();
    }
    for cleaned in candidates.difference(&shown) {
        for table in [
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
        ] {
            transaction
                .execute(
                    &format!("DELETE FROM {table} WHERE thread_id=?1"),
                    [cleaned],
                )
                .unwrap();
        }
        transaction
            .execute(
                "DELETE FROM orchestration_events WHERE stream_id=?1 AND event_type NOT IN ('thread.created','thread.deleted')",
                [cleaned],
            )
            .unwrap();
        transaction
            .execute(
                "DELETE FROM orchestration_v2_effect_outbox WHERE thread_id=?1",
                [cleaned],
            )
            .unwrap();
        transaction.execute("UPDATE orchestration_events SET payload_json=json_remove(json_set(payload_json,'$.title','Deleted thread'),'$.guestShare') WHERE stream_id=?1 AND event_type IN ('thread.created','thread.deleted')",[cleaned]).unwrap();
        transaction.execute("UPDATE orchestration_v2_projection_threads SET title='Deleted thread',payload_json=json_remove(json_set(payload_json,'$.title','Deleted thread'),'$.guestShare') WHERE thread_id=?1",[cleaned]).unwrap();
    }
    transaction.execute("INSERT INTO orchestration_command_receipts VALUES (?1,'thread',?2,'thread.delete','accepted')",[command,thread]).unwrap();
    transaction.commit().unwrap();
    for id in deleting {
        std::fs::rename(
            state.join(format!("{id}.json")),
            state.join(format!("{id}.deleted")),
        )
        .unwrap();
    }
    record(dir, "delete-commands", &format!("{command} {thread}"));
    json!({"_tag":"Success","value":{"sequence":1}})
}

/// Management controls whose persisted pin, settlement and visit facts are
/// compared against the real release through production purge observation.
pub(super) fn metadata(dir: &Path, payload: &Value) -> Value {
    let state = dir.parent().unwrap().join("t3-state");
    let id = payload["threadId"].as_str().unwrap();
    let file = state.join(format!("{id}.json"));
    let mut raw: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let environment: std::collections::BTreeMap<String, String> =
        serde_json::from_slice(&std::fs::read(dir.join("fixture-environment.json")).unwrap())
            .unwrap();
    let db = instrukt_core::state_db::rusqlite::Connection::open(
        Path::new(&environment["T3CODE_HOME"]).join("userdata/statev2.sqlite"),
    )
    .unwrap();
    let original: String = db
        .query_row(
            "SELECT payload_json FROM orchestration_v2_projection_threads WHERE thread_id=?1",
            [id],
            |row| row.get(0),
        )
        .unwrap();
    let mut native: Value = serde_json::from_str(&original).unwrap();
    let at = now(dir).to_string();
    match payload["type"].as_str().unwrap() {
        "thread.visit" => {
            let at = payload["visitedAt"]
                .as_str()
                .unwrap()
                .parse::<jiff::Timestamp>()
                .unwrap()
                .as_millisecond();
            native["opens"] = json!({"openedAt":at,"score":1,"picks":[]});
        }
        "thread.pin" => {
            native["pinnedAt"] = json!(at);
            native["settledOverride"] = json!("active");
            native["settledAt"] = Value::Null;
            raw["settled"] = json!(false);
        }
        "thread.settle" => {
            native["pinnedAt"] = Value::Null;
            native["settledOverride"] = json!("settled");
            native["settledAt"] = json!(at);
            raw["settled"] = json!(true);
            raw["settledAt"] = json!(at);
        }
        _ => unreachable!(),
    }
    if payload["type"] != "thread.visit" {
        native["updatedAt"] = json!(at);
        raw["updatedAt"] = json!(at);
        db.execute(
            "UPDATE orchestration_v2_projection_threads SET updated_at=?2 WHERE thread_id=?1",
            [id, &at],
        )
        .unwrap();
    }
    db.execute(
        "UPDATE orchestration_v2_projection_threads SET payload_json=?2 WHERE thread_id=?1",
        [id, &native.to_string()],
    )
    .unwrap();
    save_thread_json(&state, id, &raw);
    db.execute("INSERT OR IGNORE INTO orchestration_command_receipts VALUES (?1,'thread',?2,?3,'accepted')",
        [payload["commandId"].as_str().unwrap(),id,payload["type"].as_str().unwrap()]).unwrap();
    json!({"_tag":"Success","value":{"sequence":1}})
}
