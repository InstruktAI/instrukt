//! Live worktree active-turn observation for T3 (`Capability::WorktreeActivity`).
//! Strictly uses live operational surfaces (`orchestration.getThreadFamily`,
//! `GET /api/projects`, `t3 thread list --project <checkout> --json`) with zero
//! `statev2.sqlite` reads.
use std::collections::BTreeSet;
use std::path::Path;

use instrukt_core::git::canonical_path;
use instrukt_core::ids::SessionRef;
use instrukt_runtime::{
    ExecutionRootMode, RuntimeAdapter, RuntimeError, SessionState, WorktreeActivity,
};
use serde_json::Value;

use crate::_projection::ThreadStatus;
use crate::_t3::T3;

fn observation_error(detail: impl Into<String>) -> RuntimeError {
    RuntimeError::Observation(detail.into())
}

fn is_non_null_timestamp_marker(shell: &Value, field: &str) -> Result<bool, RuntimeError> {
    match shell.get(field) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::String(_)) => Ok(true),
        Some(_) => Err(observation_error(format!(
            "malformed `{field}` in T3 thread family shell"
        ))),
    }
}

fn validate_optional_background_tasks(
    value: Option<&Value>,
    surface: &str,
) -> Result<bool, RuntimeError> {
    match value {
        None => Ok(false),
        Some(Value::Array(items)) => Ok(!items.is_empty()),
        Some(_) => Err(observation_error(format!(
            "malformed `pendingBackgroundTasks` in T3 {surface}"
        ))),
    }
}

fn validate_optional_blocked_wait(
    value: Option<&Value>,
    surface: &str,
) -> Result<bool, RuntimeError> {
    match value {
        None => Ok(false),
        Some(Value::Bool(blocked)) => Ok(*blocked),
        Some(_) => Err(observation_error(format!(
            "malformed `blockedOnThreadWait` in T3 {surface}"
        ))),
    }
}

fn evaluate_matching_shell(
    id: &str,
    shell: &Value,
) -> Result<Option<WorktreeActivity>, RuntimeError> {
    let raw_status = shell.get("status").and_then(Value::as_str).ok_or_else(|| {
        observation_error("missing or non-string `status` in T3 thread family shell")
    })?;
    let status = ThreadStatus::parse(raw_status).ok_or_else(|| {
        observation_error(format!(
            "unrecognized T3 thread family shell status `{raw_status}`"
        ))
    })?;

    let active_run_status = match shell.get("activityRunStatus") {
        None | Some(Value::Null) => None,
        Some(Value::String(run_status))
            if matches!(
                run_status.as_str(),
                "preparing" | "starting" | "running" | "waiting"
            ) =>
        {
            Some(run_status.as_str())
        }
        Some(other) => {
            return Err(observation_error(format!(
                "unrecognized `activityRunStatus` in T3 thread family shell: {other}"
            )));
        }
    };

    let has_pending_request = match shell.get("pendingRuntimeRequest") {
        None | Some(Value::Null) => false,
        Some(Value::Object(_)) => true,
        Some(_) => {
            return Err(observation_error(
                "malformed `pendingRuntimeRequest` in T3 thread family shell",
            ));
        }
    };

    let has_background_tasks = validate_optional_background_tasks(
        shell.get("pendingBackgroundTasks"),
        "thread family shell",
    )?;
    let blocked_on_wait =
        validate_optional_blocked_wait(shell.get("blockedOnThreadWait"), "thread family shell")?;

    let reason = if matches!(
        status.state(),
        SessionState::Running | SessionState::NeedsInput
    ) {
        Some(format!("thread status `{raw_status}`"))
    } else if let Some(run_status) = active_run_status {
        Some(format!("activityRunStatus `{run_status}`"))
    } else if has_pending_request {
        Some("pending runtime request".into())
    } else if has_background_tasks {
        Some("pending background tasks".into())
    } else if blocked_on_wait {
        Some("blocked on thread wait".into())
    } else {
        None
    };

    match reason {
        Some(reason) => {
            let session = SessionRef::parse(&format!("t3:{id}"))
                .map_err(|e| observation_error(format!("invalid T3 thread id `{id}`: {e}")))?;
            Ok(Some(WorktreeActivity::Active { session, reason }))
        }
        None => Ok(None),
    }
}

/// Evaluates every `OrchestrationV2ThreadShell` row in a `getThreadFamily` response.
pub(crate) fn evaluate_family_shells(
    response: &Value,
    target_worktree: &Path,
    checked: &mut BTreeSet<String>,
) -> Result<WorktreeActivity, RuntimeError> {
    let threads = response
        .get("threads")
        .and_then(Value::as_array)
        .ok_or_else(|| observation_error("T3 thread family response is missing `threads` array"))?;

    for shell in threads {
        if !shell.is_object() {
            return Err(observation_error(
                "T3 thread family row is not a JSON object",
            ));
        }
        let id = shell
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| observation_error("T3 thread family row is missing non-empty `id`"))?;
        checked.insert(id.to_owned());

        if is_non_null_timestamp_marker(shell, "archivedAt")?
            || is_non_null_timestamp_marker(shell, "deletedAt")?
        {
            continue;
        }

        let shell_worktree = match shell.get("worktreePath") {
            None | Some(Value::Null) => continue,
            Some(Value::String(path)) if path.is_empty() => continue,
            Some(Value::String(path)) => canonical_path(Path::new(path)),
            Some(_) => {
                return Err(observation_error(
                    "malformed `worktreePath` in T3 thread family shell",
                ));
            }
        };

        if shell_worktree != target_worktree {
            continue;
        }

        if let Some(active) = evaluate_matching_shell(id, shell)? {
            return Ok(active);
        }
    }

    Ok(WorktreeActivity::Idle)
}

/// Decodes `t3 thread list --project <checkout> --json` output strictly and selects
/// candidate thread IDs that are not yet in `checked` and may be active or supervising
/// delegated work.
pub(crate) fn select_list_candidates(
    list_json: &str,
    checked: &BTreeSet<String>,
) -> Result<Vec<String>, RuntimeError> {
    let listed: Vec<Value> = serde_json::from_str(list_json)
        .map_err(|e| observation_error(format!("invalid T3 thread list JSON: {e}")))?;

    let mut candidates = Vec::new();
    for item in &listed {
        if !item.is_object() {
            return Err(observation_error(
                "T3 thread list entry is not a JSON object",
            ));
        }
        let id = item
            .get("threadId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| observation_error("T3 thread list entry is missing `threadId`"))?;
        let raw_status = item
            .get("status")
            .and_then(Value::as_str)
            .ok_or_else(|| observation_error("T3 thread list entry is missing `status`"))?;
        let status = ThreadStatus::parse(raw_status).ok_or_else(|| {
            observation_error(format!("unrecognized T3 thread list status `{raw_status}`"))
        })?;
        let has_bg =
            validate_optional_background_tasks(item.get("pendingBackgroundTasks"), "thread list")?;
        let blocked =
            validate_optional_blocked_wait(item.get("blockedOnThreadWait"), "thread list")?;
        let has_pending_requests = match item.get("pendingRequestCount") {
            None | Some(Value::Null) => false,
            Some(count) => {
                count.as_u64().ok_or_else(|| {
                    observation_error("malformed `pendingRequestCount` in T3 thread list")
                })? > 0
            }
        };

        let potentially_active = matches!(
            status.state(),
            SessionState::Running | SessionState::NeedsInput
        ) || has_bg
            || blocked
            || has_pending_requests;

        if potentially_active && !checked.contains(id) {
            candidates.push(id.to_owned());
        }
    }
    Ok(candidates)
}

pub(crate) fn observe(
    adapter: &T3,
    checkout: &Path,
    worktree: &Path,
    hint_session: Option<&SessionRef>,
) -> Result<WorktreeActivity, RuntimeError> {
    let target = canonical_path(worktree);
    let home = adapter.operation_home()?;
    let timeout = adapter.default_read_timeout();
    let mut checked = BTreeSet::new();

    if let Some(hint) = hint_session
        && hint.runtime.as_str() == "t3"
    {
        let family = crate::_t3_readiness::get_thread_family(
            &home,
            &adapter.env,
            adapter.read_lease(),
            hint.id.as_str(),
            timeout,
        )?;
        if let active @ WorktreeActivity::Active { .. } =
            evaluate_family_shells(&family, &target, &mut checked)?
        {
            return Ok(active);
        }
    }

    let root = adapter.execution_root(checkout, ExecutionRootMode::Check)?;
    if root.project_id.is_none() {
        return Ok(WorktreeActivity::Idle);
    }

    let out = adapter.call_cli(
        &[
            "thread",
            "list",
            "--project",
            &checkout.to_string_lossy(),
            "--json",
        ],
        None,
    )?;
    let candidates = select_list_candidates(&out, &checked)?;
    for thread_id in candidates {
        if checked.contains(&thread_id) {
            continue;
        }
        let family = crate::_t3_readiness::get_thread_family(
            &home,
            &adapter.env,
            adapter.read_lease(),
            &thread_id,
            timeout,
        )?;
        if let active @ WorktreeActivity::Active { .. } =
            evaluate_family_shells(&family, &target, &mut checked)?
        {
            return Ok(active);
        }
    }

    Ok(WorktreeActivity::Idle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn family_shells_detect_every_live_activity_signal_and_skip_archived_deleted_or_other_worktrees()
    -> Result<(), RuntimeError> {
        let target = Path::new("/repo/wt-a");

        // Empty family -> Idle
        let mut checked = BTreeSet::new();
        assert_eq!(
            evaluate_family_shells(&json!({"threads": []}), target, &mut checked)?,
            WorktreeActivity::Idle
        );

        // Archived, deleted, other-worktree, and idle rows -> Idle, with IDs recorded in checked
        let benign = json!({
            "threads": [
                {"id": "t-arch", "status": "running", "worktreePath": "/repo/wt-a", "archivedAt": "2026-11-10T00:00:00Z"},
                {"id": "t-del", "status": "running", "worktreePath": "/repo/wt-a", "deletedAt": "2026-11-10T00:00:00Z"},
                {"id": "t-other", "status": "running", "worktreePath": "/repo/wt-b"},
                {"id": "t-idle", "status": "idle", "worktreePath": "/repo/wt-a", "activityRunStatus": null, "pendingRuntimeRequest": null, "pendingBackgroundTasks": [], "blockedOnThreadWait": false}
            ]
        });
        assert_eq!(
            evaluate_family_shells(&benign, target, &mut checked)?,
            WorktreeActivity::Idle
        );
        assert!(checked.contains("t-arch"));
        assert!(checked.contains("t-del"));
        assert!(checked.contains("t-other"));
        assert!(checked.contains("t-idle"));

        // Every active signal individually triggers Active
        let active_cases = [
            json!({"id": "s-run", "status": "running", "worktreePath": "/repo/wt-a"}),
            json!({"id": "s-input", "status": "waiting_for_approval", "worktreePath": "/repo/wt-a"}),
            json!({"id": "s-ars", "status": "idle", "worktreePath": "/repo/wt-a", "activityRunStatus": "preparing"}),
            json!({"id": "s-req", "status": "idle", "worktreePath": "/repo/wt-a", "pendingRuntimeRequest": {"id": "req-1"}}),
            json!({"id": "s-bg", "status": "idle", "worktreePath": "/repo/wt-a", "pendingBackgroundTasks": [{"taskId": "bg-1"}]}),
            json!({"id": "s-wait", "status": "idle", "worktreePath": "/repo/wt-a", "blockedOnThreadWait": true}),
        ];
        for row in active_cases {
            let mut seen = BTreeSet::new();
            let outcome = evaluate_family_shells(&json!({"threads": [row]}), target, &mut seen)?;
            assert!(matches!(outcome, WorktreeActivity::Active { .. }));
        }
        Ok(())
    }

    #[test]
    fn family_shells_fail_closed_on_malformed_or_unrecognized_fields() {
        let target = Path::new("/repo/wt-a");
        let malformed = [
            json!({}),
            json!({"threads": "not-an-array"}),
            json!({"threads": [{"status": "idle"}]}),
            json!({"threads": [{"id": "t1", "status": "mystery_state", "worktreePath": "/repo/wt-a"}]}),
            json!({"threads": [{"id": "t1", "status": "idle", "worktreePath": "/repo/wt-a", "activityRunStatus": "completed"}]}),
            json!({"threads": [{"id": "t1", "status": "idle", "worktreePath": "/repo/wt-a", "pendingRuntimeRequest": "not-an-object"}]}),
            json!({"threads": [{"id": "t1", "status": "idle", "worktreePath": "/repo/wt-a", "pendingBackgroundTasks": "bad"}]}),
            json!({"threads": [{"id": "t1", "status": "idle", "worktreePath": "/repo/wt-a", "blockedOnThreadWait": "yes"}]}),
        ];
        for payload in malformed {
            let mut seen = BTreeSet::new();
            assert!(
                evaluate_family_shells(&payload, target, &mut seen).is_err(),
                "expected fail-closed error for {payload}"
            );
        }
    }

    #[test]
    fn list_candidates_filter_checked_and_fail_closed_on_malformed_entries()
    -> Result<(), RuntimeError> {
        let checked = BTreeSet::from(["t-already".to_owned()]);
        let raw = json!([
            {"threadId": "t-already", "status": "running"},
            {"threadId": "t-idle", "status": "idle", "pendingRequestCount": 0},
            {"threadId": "t-wait", "status": "waiting"},
            {"threadId": "t-bg", "status": "idle", "pendingBackgroundTasks": [{"taskId": "1"}]},
            {"threadId": "t-blocked", "status": "idle", "blockedOnThreadWait": true},
            {"threadId": "t-req", "status": "idle", "pendingRequestCount": 1}
        ])
        .to_string();
        let selected = select_list_candidates(&raw, &checked)?;
        assert_eq!(selected, vec!["t-wait", "t-bg", "t-blocked", "t-req"]);

        let bad_status = json!([{"threadId": "t-bad", "status": "unknown_status"}]).to_string();
        assert!(select_list_candidates(&bad_status, &checked).is_err());

        let bad_bg =
            json!([{"threadId": "t-bad", "status": "idle", "pendingBackgroundTasks": 123}])
                .to_string();
        assert!(select_list_candidates(&bad_bg, &checked).is_err());

        let bad_wait =
            json!([{"threadId": "t-bad", "status": "idle", "blockedOnThreadWait": "true"}])
                .to_string();
        assert!(select_list_candidates(&bad_wait, &checked).is_err());
        Ok(())
    }
}
