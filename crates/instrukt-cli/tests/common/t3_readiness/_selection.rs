//! `thread.model-selection.set` as the pinned release answers it, compared with
//! that release in the T3 contract.
use super::save_thread_json;
use serde_json::{Value, json};
use std::{io::Write as _, path::Path};

/// Sets what a thread runs on. A change to another provider instance is
/// refused while a run is active, and a refused command ID keeps its refusal.
/// Every command is recorded in `selection-changes`.
pub(super) fn set(dir: &Path, payload: &Value) -> Value {
    let state = dir.parent().unwrap().join("t3-state");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(state.join("state.lock"))
        .unwrap();
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive).unwrap();
    let command = payload["commandId"].as_str().unwrap();
    let id = payload["threadId"].as_str().unwrap();
    let selection = &payload["modelSelection"];
    let refusal = |name: &str, message: &str, cause: Value| {
        let mut native = json!({"name":name,"message":message});
        if !cause.is_null() {
            native["cause"] = cause;
        }
        json!({"_tag":"Failure","cause":[{"_tag":"Fail","error":{
            "_tag":"OrchestrationV2DispatchCommandError","commandId":command,
            "commandType":payload["type"],"message":message,"detail":message,"cause":native}}]})
    };
    let recorded = changes(&state);
    let answer = if let Some(first) = recorded
        .iter()
        .find(|change| change["command"] == command && change["refused"].is_string())
    {
        refusal(
            "OrchestratorCommandPreviouslyRejectedError",
            &format!(
                "Command {command} was previously rejected: {}",
                first["refused"].as_str().unwrap()
            ),
            Value::Null,
        )
    } else if let Ok(bytes) = std::fs::read(state.join(format!("{id}.json"))) {
        let snapshot: Value =
            serde_json::from_slice(&std::fs::read(dir.join("snapshot.json")).unwrap()).unwrap();
        let known = snapshot["providers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|provider| provider["instanceId"] == selection["instanceId"]);
        let mut thread: Value = serde_json::from_slice(&bytes).unwrap();
        let active = matches!(
            thread["status"].as_str(),
            Some("preparing" | "starting" | "running" | "waiting")
        );
        if !known {
            let missing = format!(
                "No orchestration provider adapter is registered for {}.",
                selection["instanceId"].as_str().unwrap()
            );
            refusal(
                "OrchestratorProviderAdapterError",
                &missing,
                json!({"name":"ProviderAdapterRegistryLookupError","message":missing}),
            )
        } else if active && thread["providerInstanceId"] != selection["instanceId"] {
            refusal(
                "OrchestratorProviderSelectionBusyError",
                &format!(
                    "Thread {id} has an active turn. Wait for it to finish, then retry the provider selection change."
                ),
                Value::Null,
            )
        } else {
            thread["modelSelection"] = selection.clone();
            thread["providerInstanceId"] = selection["instanceId"].clone();
            thread["model"] = selection["model"].clone();
            save_thread_json(&state, id, &thread);
            super::_quota::announce(&state, id);
            json!({"_tag":"Success","value":{"sequence":1}})
        }
    } else {
        let missing = format!("No orchestration projection exists for thread {id}.");
        refusal(
            "OrchestratorProjectionError",
            &missing,
            json!({"name":"ProjectionStoreThreadNotFoundError","message":missing}),
        )
    };
    let mut log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(state.join("selection-changes"))
        .unwrap();
    writeln!(
        log,
        "{}",
        json!({"command":command,"thread":id,"selection":selection,
            "refused":answer.pointer("/cause/0/error/detail")})
    )
    .unwrap();
    answer
}

fn changes(state: &Path) -> Vec<Value> {
    std::fs::read_to_string(state.join("selection-changes"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}
