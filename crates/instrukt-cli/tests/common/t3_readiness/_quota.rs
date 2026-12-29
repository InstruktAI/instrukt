//! What the pinned release does about a run that ends on its quota: it tells
//! every subscriber of its thread changes, and it continues that run on
//! another selection while the run is still the thread's last one. Compared
//! with that release in the T3 contract.
use super::save_thread_json;
use serde_json::{Value, json};
use std::{
    io::Write as _,
    net::TcpStream,
    path::Path,
    time::{Duration, Instant},
};

/// The threads that changed, one a line: line `n` is event `n + 1`.
pub const CHANGES: &str = "thread-changes";
/// Each opened stream, by the sequence it asked for.
pub const STREAMS: &str = "thread-streams";
/// The last sequence a stream was at when it said it was up to date.
pub const MARKED: &str = "thread-streams-marked";
/// While it exists, no stream is served: the server ends each one.
pub const STREAMS_OFF: &str = "thread-streams-off";
/// The first sequence that can still be replayed, when some cannot.
pub const PRUNED: &str = "thread-changes-pruned";

fn changed(state: &Path) -> Vec<String> {
    std::fs::read_to_string(state.join(CHANGES))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn append(state: &Path, file: &str, line: &str) {
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(state.join(file))
        .unwrap();
    writeln!(file, "{line}").unwrap();
}

/// Has every open stream report thread `id` as it is by then.
pub fn announce(state: &Path, id: &str) {
    append(state, CHANGES, id);
}

/// The newest event.
pub(super) fn head(state: &Path) -> usize {
    changed(state).len() + 1
}

fn thread(state: &Path, id: &str) -> Option<Value> {
    let bytes = std::fs::read(state.join(format!("{id}.json"))).ok()?;
    Some(serde_json::from_slice(&bytes).unwrap())
}

/// The input whose run is the last one `thread` executed.
fn last_run(thread: &Value) -> Option<&Value> {
    thread["messages"]
        .as_array()?
        .iter()
        .find(|message| message["role"] == "user" && message["runId"] == thread["latestRunId"])
}

fn row(state: &Path, sequence: usize, id: &str) -> Value {
    let Some(thread) = thread(state, id) else {
        return json!({"kind":"thread.removed","sequence":sequence,"threadId":id});
    };
    let quota = last_run(&thread).is_some_and(|run| run["quota"].is_object());
    json!({"kind":"thread.updated","sequence":sequence,"thread":{
        "id":id,"status":thread["status"],"latestRunId":thread["latestRunId"],
        "lastErrorClass":if quota { json!("usage_limit") } else { Value::Null }}})
}

/// `orchestration.subscribeShell` from a sequence: the project metadata, the
/// changes missed, the heartbeat of a quiet stream, the marker that says it has
/// caught up, then each change as it is made.
pub(super) fn stream(
    dir: &Path,
    socket: &mut tungstenite::WebSocket<TcpStream>,
    request: &Value,
    authorized: &dyn Fn() -> bool,
) {
    let state = dir.parent().unwrap().join("t3-state");
    let after = request["payload"]["afterSequence"].as_u64().unwrap();
    assert_eq!(request["payload"]["httpSnapshotFallback"], true);
    append(&state, STREAMS, &after.to_string());
    let mut read = usize::try_from(after).unwrap();
    let send = |socket: &mut tungstenite::WebSocket<TcpStream>, values: Vec<Value>| {
        socket
            .send(tungstenite::Message::Text(
                json!({"_tag":"Chunk","requestId":request["id"],"values":values})
                    .to_string()
                    .into(),
            ))
            .is_ok()
            && acknowledged(socket)
    };
    let pruned: usize =
        std::fs::read_to_string(state.join(PRUNED)).map_or(0, |text| text.parse().unwrap());
    let head = head(&state);
    if read < pruned || read > head {
        send(socket, vec![json!({"kind":"snapshot-required"})]);
        return;
    }
    let metadata = json!({"kind":"snapshot","snapshot":{"snapshotSequence":head,"projects":[],
        "threads":[],"archivedThreads":[]}});
    if !send(socket, vec![metadata]) {
        return;
    }
    let mut marked = false;
    while authorized() && !state.join(STREAMS_OFF).exists() {
        let changes = changed(&state);
        while read <= changes.len() {
            let item = row(&state, read + 1, &changes[read - 1]);
            if !send(socket, vec![item]) {
                return;
            }
            read += 1;
        }
        if !marked {
            marked = true;
            let heartbeat = json!({"_tag":"Pong"}).to_string();
            if socket
                .send(tungstenite::Message::Text(heartbeat.into()))
                .is_err()
            {
                return;
            }
            if !send(socket, vec![json!({"kind":"synchronized"})]) {
                return;
            }
            std::fs::write(state.join(MARKED), read.to_string()).unwrap();
        }
        std::thread::sleep(Duration::from_millis(10));
        if !state.exists() {
            return;
        }
    }
}

/// Whether the client took the last chunk; the next one waits for that.
fn acknowledged(socket: &mut tungstenite::WebSocket<TcpStream>) -> bool {
    let given_up = Instant::now() + Duration::from_secs(5);
    while Instant::now() < given_up {
        match socket.read() {
            Ok(tungstenite::Message::Text(text)) => {
                let frame: Value = serde_json::from_str(&text).unwrap();
                if frame["_tag"] == "Ack" {
                    return true;
                }
            }
            Ok(tungstenite::Message::Ping(_) | tungstenite::Message::Pong(_)) => {}
            _ => return false,
        }
    }
    false
}

/// `message.dispatch` with `manualContinuationOfRunId`.
pub(super) fn go_on(dir: &Path, payload: &Value) -> Value {
    let state = dir.parent().unwrap().join("t3-state");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(state.join("state.lock"))
        .unwrap();
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive).unwrap();
    let id = payload["threadId"].as_str().unwrap();
    let command = payload["commandId"].as_str().unwrap();
    let source = &payload["manualContinuationOfRunId"];
    let Some(mut thread) = thread(&state, id) else {
        let missing = format!("No orchestration projection exists for thread {id}.");
        return refusal(
            payload,
            &json!({"name":"OrchestratorProjectionError","message":missing,
                "cause":{"name":"ProjectionStoreThreadNotFoundError","message":missing}}),
        );
    };
    let resumable = last_run(&thread).is_some_and(|run| {
        run["runId"] == *source
            && (run["runStatus"] == "interrupted"
                || (run["runStatus"] == "failed" && run["quota"].is_object()))
    }) && payload["dispatchMode"]["type"] == "start_immediately"
        && thread["archived"] != true
        && thread["pendingRequestCount"].as_u64().unwrap_or(0) == 0;
    let selection = &payload["modelSelection"];
    append(
        &state,
        "continuations",
        &json!({"thread":id,"run":source,"selection":selection,"refused":!resumable}).to_string(),
    );
    if !resumable {
        return refusal(
            payload,
            &json!({"name":"Error","message":"This thread can no longer be resumed from that run."}),
        );
    }
    let messages = thread["messages"].as_array_mut().unwrap();
    let run = format!("run:{id}:{}", messages.len() + 2);
    messages.push(
        json!({"id":command,"role":"user","text":"","runId":run,"queued":false,
        "continues":source,"requestedAt":"2026-11-06T10:00:00Z",
        "startedAt":"2026-11-06T10:00:00Z","completedAt":null}),
    );
    thread["latestRunId"] = json!(run);
    thread["activeRunId"] = json!(run);
    thread["status"] = json!("running");
    thread["settled"] = json!(false);
    thread["settledAt"] = Value::Null;
    thread["snoozed"] = json!(false);
    thread["modelSelection"] = selection.clone();
    thread["providerInstanceId"] = selection["instanceId"].clone();
    thread["model"] = selection["model"].clone();
    save_thread_json(&state, id, &thread);
    announce(&state, id);
    json!({"_tag":"Success","value":{"sequence":head(&state)}})
}

fn refusal(payload: &Value, cause: &Value) -> Value {
    let message = format!(
        "Failed to dispatch orchestration command {} ({}).",
        payload["type"].as_str().unwrap(),
        payload["commandId"].as_str().unwrap()
    );
    json!({"_tag":"Failure","cause":[{"_tag":"Fail","error":{
        "_tag":"OrchestrationV2DispatchCommandError","commandId":payload["commandId"],
        "commandType":payload["type"],"message":message,"detail":cause["message"],
        "cause":{"name":"OrchestratorDispatchError","message":message,"cause":cause}}}]})
}

/// What a run executed on: its own selection once it has ended, else what the
/// thread runs on.
pub(super) fn selection(thread: &Value, input: &Value) -> Value {
    input.get("selection").cloned().unwrap_or_else(
        || json!({"instanceId":thread["providerInstanceId"],"model":thread["model"]}),
    )
}

/// The failure T3 records of each run that ended on its quota.
pub(super) fn failures(thread: &Value) -> Vec<Value> {
    thread["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|input| input["quota"].is_object())
        .map(|input| {
            json!({"type":"error","runId":input["runId"],"updatedAt":input["quota"]["at"],
                "failure":{"class":"usage_limit","message":"The usage limit was reached.",
                    "resetAt":input["quota"]["resetsAt"]}})
        })
        .collect()
}
