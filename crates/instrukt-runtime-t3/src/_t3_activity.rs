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

fn obs_err(detail: impl Into<String>) -> RuntimeError {
    RuntimeError::Observation(detail.into())
}

fn opt_timestamp_present(shell: &Value, field: &str) -> Result<bool, RuntimeError> {
    match shell.get(field) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::String(_)) => Ok(true),
        Some(_) => Err(obs_err(format!(
            "malformed `{field}` in T3 thread family shell"
        ))),
    }
}

fn opt_bg_tasks(value: Option<&Value>, surface: &str) -> Result<bool, RuntimeError> {
    match value {
        None => Ok(false),
        Some(Value::Array(items)) => Ok(!items.is_empty()),
        Some(_) => Err(obs_err(format!(
            "malformed `pendingBackgroundTasks` in T3 {surface}"
        ))),
    }
}

fn opt_blocked_wait(value: Option<&Value>, surface: &str) -> Result<bool, RuntimeError> {
    match value {
        None => Ok(false),
        Some(Value::Bool(blocked)) => Ok(*blocked),
        Some(_) => Err(obs_err(format!(
            "malformed `blockedOnThreadWait` in T3 {surface}"
        ))),
    }
}

fn evaluate_matching_shell(
    id: &str,
    shell: &Value,
) -> Result<Option<WorktreeActivity>, RuntimeError> {
    let raw_status = shell
        .get("status")
        .and_then(Value::as_str)
        .ok_or_else(|| obs_err("missing or non-string `status` in T3 thread family shell"))?;
    let status = ThreadStatus::parse(raw_status).ok_or_else(|| {
        obs_err(format!(
            "unrecognized T3 thread family shell status `{raw_status}`"
        ))
    })?;
    let active_run = match shell.get("activityRunStatus") {
        None | Some(Value::Null) => None,
        Some(Value::String(s))
            if matches!(s.as_str(), "preparing" | "starting" | "running" | "waiting") =>
        {
            Some(s.as_str())
        }
        Some(other) => {
            return Err(obs_err(format!(
                "unrecognized `activityRunStatus`: {other}"
            )));
        }
    };
    let has_request = match shell.get("pendingRuntimeRequest") {
        None | Some(Value::Null) => false,
        Some(Value::Object(_)) => true,
        Some(_) => {
            return Err(obs_err(
                "malformed `pendingRuntimeRequest` in T3 thread family shell",
            ));
        }
    };
    let has_bg = opt_bg_tasks(shell.get("pendingBackgroundTasks"), "thread family shell")?;
    let blocked = opt_blocked_wait(shell.get("blockedOnThreadWait"), "thread family shell")?;

    let reason = if matches!(
        status.state(),
        SessionState::Running | SessionState::NeedsInput
    ) {
        Some(format!("thread status `{raw_status}`"))
    } else if let Some(s) = active_run {
        Some(format!("activityRunStatus `{s}`"))
    } else if has_request {
        Some("pending runtime request".into())
    } else if has_bg {
        Some("pending background tasks".into())
    } else if blocked {
        Some("blocked on thread wait".into())
    } else {
        None
    };

    reason
        .map(|reason| {
            SessionRef::parse(&format!("t3:{id}"))
                .map(|session| WorktreeActivity::Active { session, reason })
                .map_err(|e| obs_err(format!("invalid T3 thread id `{id}`: {e}")))
        })
        .transpose()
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
        .ok_or_else(|| obs_err("T3 thread family response is missing `threads` array"))?;
    for shell in threads {
        if !shell.is_object() {
            return Err(obs_err("T3 thread family row is not a JSON object"));
        }
        let id = shell
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| obs_err("T3 thread family row is missing non-empty `id`"))?;
        checked.insert(id.to_owned());
        if opt_timestamp_present(shell, "archivedAt")? || opt_timestamp_present(shell, "deletedAt")?
        {
            continue;
        }
        let matched = match shell.get("worktreePath") {
            None | Some(Value::Null) => false,
            Some(Value::String(p)) if p.is_empty() => false,
            Some(Value::String(p)) => canonical_path(Path::new(p)) == target_worktree,
            Some(_) => {
                return Err(obs_err(
                    "malformed `worktreePath` in T3 thread family shell",
                ));
            }
        };
        if matched && let Some(active) = evaluate_matching_shell(id, shell)? {
            return Ok(active);
        }
    }
    Ok(WorktreeActivity::Idle)
}

/// Strictly decodes `t3 thread list --project <checkout> --json` and returns
/// candidate thread IDs not yet in `checked` that may be active or supervising work.
pub(crate) fn select_list_candidates(
    list_json: &str,
    checked: &BTreeSet<String>,
) -> Result<Vec<String>, RuntimeError> {
    let listed: Vec<Value> = serde_json::from_str(list_json)
        .map_err(|e| obs_err(format!("invalid T3 thread list JSON: {e}")))?;
    let mut candidates = Vec::new();
    for item in &listed {
        if !item.is_object() {
            return Err(obs_err("T3 thread list entry is not a JSON object"));
        }
        let id = item
            .get("threadId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| obs_err("T3 thread list entry is missing `threadId`"))?;
        let raw_status = item
            .get("status")
            .and_then(Value::as_str)
            .ok_or_else(|| obs_err("T3 thread list entry is missing `status`"))?;
        let status = ThreadStatus::parse(raw_status)
            .ok_or_else(|| obs_err(format!("unrecognized T3 thread list status `{raw_status}`")))?;
        let has_bg = opt_bg_tasks(item.get("pendingBackgroundTasks"), "thread list")?;
        let blocked = opt_blocked_wait(item.get("blockedOnThreadWait"), "thread list")?;
        let has_req = match item.get("pendingRequestCount") {
            None | Some(Value::Null) => false,
            Some(v) => {
                v.as_u64()
                    .ok_or_else(|| obs_err("malformed `pendingRequestCount`"))?
                    > 0
            }
        };
        let active_candidate = matches!(
            status.state(),
            SessionState::Running | SessionState::NeedsInput
        ) || has_bg
            || blocked
            || has_req;
        if active_candidate && !checked.contains(id) {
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

    if adapter
        .execution_root(checkout, ExecutionRootMode::Check)?
        .project_id
        .is_none()
    {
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
    for thread_id in select_list_candidates(&out, &checked)? {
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
        let mut checked = BTreeSet::new();
        assert_eq!(
            evaluate_family_shells(&json!({"threads": []}), target, &mut checked)?,
            WorktreeActivity::Idle
        );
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
        for id in ["t-arch", "t-del", "t-other", "t-idle"] {
            assert!(checked.contains(id));
        }
        for row in [
            json!({"id": "s-run", "status": "running", "worktreePath": "/repo/wt-a"}),
            json!({"id": "s-input", "status": "waiting_for_approval", "worktreePath": "/repo/wt-a"}),
            json!({"id": "s-ars", "status": "idle", "worktreePath": "/repo/wt-a", "activityRunStatus": "preparing"}),
            json!({"id": "s-req", "status": "idle", "worktreePath": "/repo/wt-a", "pendingRuntimeRequest": {"id": "req-1"}}),
            json!({"id": "s-bg", "status": "idle", "worktreePath": "/repo/wt-a", "pendingBackgroundTasks": [{"taskId": "bg-1"}]}),
            json!({"id": "s-wait", "status": "idle", "worktreePath": "/repo/wt-a", "blockedOnThreadWait": true}),
        ] {
            let mut seen = BTreeSet::new();
            assert!(matches!(
                evaluate_family_shells(&json!({"threads": [row]}), target, &mut seen)?,
                WorktreeActivity::Active { .. }
            ));
        }
        Ok(())
    }

    #[test]
    fn family_shells_fail_closed_on_malformed_or_unrecognized_fields() {
        let target = Path::new("/repo/wt-a");
        for payload in [
            json!({}),
            json!({"threads": "not-an-array"}),
            json!({"threads": [{"status": "idle"}]}),
            json!({"threads": [{"id": "t1", "status": "mystery_state", "worktreePath": "/repo/wt-a"}]}),
            json!({"threads": [{"id": "t1", "status": "idle", "worktreePath": "/repo/wt-a", "activityRunStatus": "completed"}]}),
            json!({"threads": [{"id": "t1", "status": "idle", "worktreePath": "/repo/wt-a", "pendingRuntimeRequest": "bad"}]}),
            json!({"threads": [{"id": "t1", "status": "idle", "worktreePath": "/repo/wt-a", "pendingBackgroundTasks": "bad"}]}),
            json!({"threads": [{"id": "t1", "status": "idle", "worktreePath": "/repo/wt-a", "blockedOnThreadWait": "yes"}]}),
        ] {
            assert!(evaluate_family_shells(&payload, target, &mut BTreeSet::new()).is_err());
        }
    }

    #[test]
    fn list_candidates_filter_checked_and_fail_closed_on_malformed_entries()
    -> Result<(), RuntimeError> {
        let checked = BTreeSet::from(["t-already".to_owned()]);
        let raw = json!([
            {"threadId": "t-already", "status": "running"},
            {"threadId": "t-idle", "status": "idle", "pendingRequestCount": 0},
            {"threadId": "t-prep", "status": "preparing"},
            {"threadId": "t-wait", "status": "waiting"},
            {"threadId": "t-bg", "status": "idle", "pendingBackgroundTasks": [{"taskId": "1"}]},
            {"threadId": "t-blocked", "status": "idle", "blockedOnThreadWait": true},
            {"threadId": "t-req", "status": "idle", "pendingRequestCount": 1}
        ])
        .to_string();
        assert_eq!(
            select_list_candidates(&raw, &checked)?,
            vec!["t-prep", "t-wait", "t-bg", "t-blocked", "t-req"]
        );
        for bad in [
            json!([{"threadId": "t-bad", "status": "unknown_status"}]).to_string(),
            json!([{"threadId": "t-bad", "status": "idle", "pendingBackgroundTasks": 123}])
                .to_string(),
            json!([{"threadId": "t-bad", "status": "idle", "blockedOnThreadWait": "true"}])
                .to_string(),
        ] {
            assert!(select_list_candidates(&bad, &checked).is_err());
        }
        Ok(())
    }
}
