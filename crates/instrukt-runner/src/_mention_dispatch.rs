//! Runner-side GitHub mention standing derivation, `waiting_for_human_approval`
//! wake/rollover (delegating workspace placement to `work.bindings.reserve_dispatch`
//! so `kind: task` stays worktree-less), and `runtime_inputs` handover.

use std::collections::BTreeMap;

use instrukt_core::config::{Admitted, Configuration, TODO_ORCHESTRATOR_ROLE};
use instrukt_core::home::Home;
use instrukt_core::ids::{RoleName, SessionRef, TodoSlug};
use instrukt_core::index::GlobalIndex;
use jiff::Timestamp;

use crate::agents::role_order;
use crate::dispatch::{DispatchContext, autostart_admits, procedure_for_role};
use crate::executions::{Execution, Executions};
use crate::github_mention::{self, MentionPayload};
use crate::inputs::{self, Entry, InputKind, Intent, MentionDeliveryGate, MentionGateOutcome};
use crate::interfaces::{
    AcceptedDispatch, ActiveTodoSummary, ClaimOutcome, Claimant, ConfirmedMentionHandover,
    DispatchReservation, HandoverDisposition, Lane, MentionStanding, MentionStandingMap,
    PendingGitHubMention, ProjectRef, RefreshedMention, SessionBinding, WorkPorts,
    WorkflowAssignments, WorkflowMentionStanding,
};
use crate::launch;
use crate::runner::considered;
use crate::runtime::Presence;
use crate::sessions::{Sessions, StartRequest};
use crate::state::StateError;

/// Derives per-todo [`MentionStanding`] for every active, unheld,
/// non-withdrawing todo of `project` before calling
/// `ReflectionPass::pull_inbound`.
pub(crate) fn build_mention_standing(
    config: &Configuration,
    work: &WorkPorts,
    workflow: &dyn WorkflowAssignments,
    project: &ProjectRef,
) -> MentionStandingMap {
    let mut map = MentionStandingMap::new();
    let autostart = match config.runner_autostart() {
        Ok(autostart) => autostart,
        Err(err) => {
            tracing::warn!(event = "autostart_unreadable", error = %err);
            return map;
        }
    };
    let active = match work.pickup.active_unheld_todos(project) {
        Ok(active) => active,
        Err(err) => {
            tracing::warn!(
                event = "active_todos_unreadable",
                project = %project.slug,
                error = %err
            );
            return map;
        }
    };
    let orchestrator_role = RoleName::parse(TODO_ORCHESTRATOR_ROLE).ok();
    for todo in active {
        let standing = match workflow.mention_standing(project, &todo.slug) {
            Ok(Some(standing)) => standing,
            Ok(None) => continue,
            Err(err) => {
                tracing::warn!(
                    event = "mention_standing_unreadable",
                    project = %project.slug,
                    todo = %todo.slug,
                    error = %err
                );
                continue;
            }
        };
        let mapped = match standing {
            WorkflowMentionStanding::InOrchestratorHands {
                waiting_for_human_approval,
            } => {
                let live_session = todo.claimed_session.clone().or_else(|| {
                    orchestrator_role.as_ref().and_then(|role| {
                        work.bindings
                            .session_binding(project, &todo.slug, role)
                            .ok()
                            .flatten()
                            .map(|b| b.session)
                    })
                });
                MentionStanding::OrchestratorAvailable {
                    waiting_for_human_approval,
                    live_session,
                }
            }
            WorkflowMentionStanding::BlockedOnPrerequisites { unmet } => {
                MentionStanding::WaitingOnPrerequisites(unmet)
            }
            WorkflowMentionStanding::ApprovedScheduledTask => MentionStanding::ScheduledTask,
            WorkflowMentionStanding::FinalizedAwaitingIntegration => MentionStanding::Finalized,
            WorkflowMentionStanding::AwaitingInitialPickup {
                phase,
                kind,
                work_gate_released,
            } => {
                if autostart_admits(&autostart, phase, kind, work_gate_released) {
                    MentionStanding::OrchestratorAvailable {
                        waiting_for_human_approval: false,
                        live_session: None,
                    }
                } else {
                    MentionStanding::NotStartedYet { kind }
                }
            }
        };
        map.insert(todo.slug, mapped);
    }
    map
}

/// Hands ready GitHub mentions over into `runtime_inputs`, waking or rolling
/// over `waiting_for_human_approval` orchestrators when needed, and returns
/// confirmed handovers (newly enqueued or already-enqueued deduplicated) so
/// work can finalize `github_mention_cursors` and `request_validators` ETags.
pub(crate) fn hand_over_mentions(
    cx: &DispatchContext<'_>,
    config: &Configuration,
    work: &WorkPorts,
    workflow: &dyn WorkflowAssignments,
    project: &ProjectRef,
    pending_mentions: Vec<PendingGitHubMention>,
) -> Vec<ConfirmedMentionHandover> {
    if pending_mentions.is_empty() {
        return Vec::new();
    }
    let active_now: BTreeMap<TodoSlug, ActiveTodoSummary> =
        match work.pickup.active_unheld_todos(project) {
            Ok(list) => list.into_iter().map(|t| (t.slug.clone(), t)).collect(),
            Err(err) => {
                tracing::warn!(
                    event = "active_todos_unreadable",
                    project = %project.slug,
                    error = %err
                );
                return Vec::new();
            }
        };
    let sessions = Sessions::new(cx.home, config, cx.env, cx.runtimes);
    let adapter = match sessions.adapter() {
        Ok(adapter) => adapter,
        Err(err) => {
            tracing::warn!(
                event = "mention_handover_runtime_unavailable",
                project = %project.slug,
                error = %err
            );
            return Vec::new();
        }
    };
    let Ok(orchestrator_role) = RoleName::parse(TODO_ORCHESTRATOR_ROLE) else {
        return Vec::new();
    };
    let index = match GlobalIndex::load_readable(cx.home) {
        Ok(index) => index.unwrap_or_default(),
        Err(err) => {
            tracing::warn!(event = "index_unreadable", error = %err);
            return Vec::new();
        }
    };

    let env = HandoverEnv {
        cx,
        config,
        work,
        workflow,
        index: &index,
        project,
        orchestrator_role: &orchestrator_role,
        sessions: &sessions,
        adapter: adapter.as_ref(),
    };
    let mut confirmed = Vec::new();
    for mention in pending_mentions {
        let Some(live_todo) = active_now.get(&mention.todo_slug) else {
            // Todo became held, iceboxed, delivered, or withdrawing meanwhile.
            continue;
        };
        if live_todo.id != mention.todo_id {
            continue;
        }
        if let Some(handover) =
            hand_over_one_mention(cx.home, cx.state, &project.slug, cx.now, mention, || {
                resolve_target_session(&env, live_todo)
            })
        {
            confirmed.push(handover);
        }
    }
    confirmed
}

fn hand_over_one_mention(
    home: &Home,
    state: &crate::state::RunnerState,
    project: &instrukt_core::ids::ProjectSlug,
    now: Timestamp,
    mention: PendingGitHubMention,
    resolve_session: impl FnOnce() -> Option<SessionRef>,
) -> Option<ConfirmedMentionHandover> {
    // Pre-wake lock-free dedup check (`F-4`): an already-enqueued waking
    // mention (for instance, a typo edit or crash-window retry) must never
    // claim, wake, or roll over an orchestrator session.
    match github_mention::is_mention_already_enqueued(home, &mention.todo_id, &mention.comment_key)
    {
        Ok(true) => {
            return Some(ConfirmedMentionHandover {
                todo_id: mention.todo_id,
                comment_key: mention.comment_key,
                target_number: mention.target_number,
                thread_key: mention.thread_key,
                comment_created_at: mention.comment_created_at,
                effective_at: mention.effective_at,
                surface_kind: mention.surface_kind,
                disposition: HandoverDisposition::AlreadyEnqueued,
            });
        }
        Ok(false) => {}
        Err(err) => {
            tracing::warn!(
                event = "github_mention_dedup_check_failed",
                project = %project,
                todo = %mention.todo_slug,
                comment_key = %mention.comment_key,
                error = %err
            );
            return None;
        }
    }
    let target_session = resolve_session()?;

    let payload = MentionPayload::from_pending(project.as_str(), &mention);
    let assignment = payload.assignment();
    let payload_json = serde_json::to_string(&payload).ok()?;
    let assignment_json = serde_json::to_string(&assignment).ok()?;
    let input_id = github_mention::input_id(&mention.todo_id, &mention.comment_key);
    let entry = Entry {
        id: &input_id,
        kind: InputKind::GitHubMention,
        assignment: Some(&assignment_json),
        source_at: Some(&mention.comment_created_at),
        arrived_at: now,
        intent: Intent::Asap,
        content: &payload_json,
    };
    let disposition = match state.write::<_, StateError>(|tx| {
        let path = crate::state::db_path(tx);
        if github_mention::is_mention_already_enqueued_in_tx(tx, &path, &input_id)? {
            return Ok(HandoverDisposition::AlreadyEnqueued);
        }
        inputs::retain(tx, &target_session, &entry)?;
        Ok(HandoverDisposition::Enqueued)
    }) {
        Ok(disposition) => disposition,
        Err(err) => {
            tracing::warn!(
                event = "github_mention_retain_failed",
                project = %project,
                todo = %mention.todo_slug,
                comment_key = %mention.comment_key,
                error = %err
            );
            return None;
        }
    };
    Some(ConfirmedMentionHandover {
        todo_id: mention.todo_id,
        comment_key: mention.comment_key,
        target_number: mention.target_number,
        thread_key: mention.thread_key,
        comment_created_at: mention.comment_created_at,
        effective_at: mention.effective_at,
        surface_kind: mention.surface_kind,
        disposition,
    })
}

struct HandoverEnv<'a> {
    cx: &'a DispatchContext<'a>,
    config: &'a Configuration,
    work: &'a WorkPorts,
    workflow: &'a dyn WorkflowAssignments,
    index: &'a GlobalIndex,
    project: &'a ProjectRef,
    orchestrator_role: &'a RoleName,
    sessions: &'a Sessions<'a>,
    adapter: &'a dyn crate::runtime::RuntimeAdapter,
}

fn resolve_target_session(
    env: &HandoverEnv<'_>,
    live_todo: &ActiveTodoSummary,
) -> Option<SessionRef> {
    if let Some(session) = &live_todo.claimed_session
        && env
            .adapter
            .read_state(session)
            .is_ok_and(|thread| thread.presence() == Presence::Present)
    {
        return Some(session.clone());
    }
    let standing = match env.workflow.mention_standing(env.project, &live_todo.slug) {
        Ok(Some(standing)) => standing,
        Ok(None) => return None,
        Err(err) => {
            tracing::warn!(
                event = "mention_standing_recheck_failed",
                project = %env.project.slug,
                todo = %live_todo.slug,
                error = %err
            );
            return None;
        }
    };
    match standing {
        WorkflowMentionStanding::InOrchestratorHands {
            waiting_for_human_approval: true,
        } => wake_approval_wait_orchestrator(env, live_todo),
        WorkflowMentionStanding::InOrchestratorHands {
            waiting_for_human_approval: false,
        } => {
            let binding = env
                .work
                .bindings
                .session_binding(env.project, &live_todo.slug, env.orchestrator_role)
                .ok()
                .flatten()?;
            env.adapter
                .read_state(&binding.session)
                .is_ok_and(|thread| thread.presence() == Presence::Present)
                .then_some(binding.session)
        }
        _ => None,
    }
}

/// Wakes or rolls over the `todo-orchestrator` for an unclaimed active todo
/// waiting on human approval (`UC-RD7`, `F-4`), delegating workspace/worktree
/// placement to `work.bindings.reserve_dispatch` so `kind: task` stays
/// worktree-less in the project checkout.
fn wake_approval_wait_orchestrator(
    env: &HandoverEnv<'_>,
    live_todo: &ActiveTodoSummary,
) -> Option<SessionRef> {
    let todo = &live_todo.slug;
    match env
        .work
        .claims
        .record_claim(env.project, todo, &Claimant::Runner)
    {
        Ok(ClaimOutcome::Claimed | ClaimOutcome::AlreadyHeld) => {}
        Ok(ClaimOutcome::ClaimedElsewhere) => return None,
        Err(err) => {
            tracing::warn!(
                event = "mention_wake_claim_failed",
                project = %env.project.slug,
                todo = %todo,
                error = %err
            );
            return None;
        }
    }
    let reservation = match env.work.bindings.reserve_dispatch(
        env.project,
        todo,
        env.orchestrator_role,
        None,
        &Lane::Work,
    ) {
        Ok(res) => res,
        Err(err) => {
            tracing::warn!(
                event = "mention_wake_reservation_failed",
                project = %env.project.slug,
                todo = %todo,
                error = %err
            );
            return None;
        }
    };
    if let DispatchReservation::Existing(binding) = &reservation
        && env
            .adapter
            .read_state(&binding.session)
            .is_ok_and(|thread| thread.presence() == Presence::Present)
    {
        if let Err(err) = env.work.claims.record_claim(
            env.project,
            todo,
            &Claimant::Session(binding.session.clone()),
        ) {
            tracing::warn!(
                event = "mention_wake_session_claim_failed",
                project = %env.project.slug,
                todo = %todo,
                session = %binding.session,
                error = %err
            );
            return None;
        }
        record_mention_execution(env, todo, &binding.session);
        return Some(binding.session.clone());
    }

    let Some(procedure) = procedure_for_role(env.index, env.config, env.orchestrator_role) else {
        tracing::warn!(
            event = "no_procedure_for_role",
            project = %env.project.slug,
            todo = %todo,
            role = %env.orchestrator_role
        );
        return None;
    };
    let prepared = match launch::prepare(env.cx.home, procedure, Some(todo.as_str()), None) {
        Ok(prepared) => prepared,
        Err(err) => {
            tracing::warn!(
                event = "mention_wake_launch_refused",
                project = %env.project.slug,
                todo = %todo,
                error = %err
            );
            return None;
        }
    };
    let order = match role_order(
        env.config,
        live_todo.agent.as_ref(),
        prepared.role.as_ref().map(RoleName::as_str),
        None,
    ) {
        Ok(order) => order,
        Err(err) => {
            tracing::warn!(event = "selection_invalid", error = %err);
            return None;
        }
    };
    let bind_role = prepared
        .role
        .clone()
        .unwrap_or_else(|| env.orchestrator_role.clone());
    let (dispatch_key, existing, placement) = match reservation {
        DispatchReservation::Existing(binding) => (binding.key.clone(), Some(binding), None),
        DispatchReservation::Start { key, worktree } => (key, None, worktree),
    };
    let label = format!("{bind_role} · {todo}");
    let request = StartRequest {
        label: &label,
        now: env.cx.now,
        invocation: env.cx.invocation,
        message: &prepared.message,
        worktree: placement.as_ref().map(|p| p.branch.as_str()),
        cwd: Some(&env.project.root),
        key: Some(&dispatch_key),
        base: placement.as_ref().map(|p| p.base.as_str()),
        from: placement.as_ref().map(|p| p.from.as_str()),
    };
    let started = match existing {
        Some(binding) => env.sessions.followup(
            &order,
            env.work.bindings.as_ref(),
            &binding.session,
            binding.worktree.as_deref(),
            binding.title.as_deref(),
            &request,
        ),
        None => env
            .sessions
            .start(&order, env.work.bindings.as_ref(), &request),
    };
    let started = match started {
        Ok(started) => started,
        Err(err) => {
            if matches!(err, crate::sessions::SessionsError::OrderExhausted { .. }) {
                let _ = env
                    .work
                    .bindings
                    .release_unstarted(env.project, todo, &dispatch_key);
                let _ = env
                    .work
                    .claims
                    .release_claim(env.project, todo, &Claimant::Runner);
            }
            tracing::warn!(
                event = "mention_wake_start_failed",
                project = %env.project.slug,
                todo = %todo,
                error = %err
            );
            return None;
        }
    };
    let binding = SessionBinding {
        title: None,
        key: started.key.clone(),
        session: started.session.clone(),
        worktree: started.worktree,
    };
    if let Err(err) = env.work.bindings.record_dispatch(
        env.project,
        todo,
        &AcceptedDispatch {
            role: bind_role.clone(),
            key: started.key,
            binding,
            occurrence: None,
        },
    ) {
        tracing::warn!(
            event = "mention_wake_record_dispatch_failed",
            project = %env.project.slug,
            todo = %todo,
            error = %err
        );
        return None;
    }
    crate::interfaces::record_session_attribution(
        env.cx.invocation.attribution(),
        env.cx.home,
        started.session.clone(),
        bind_role,
        started.selection.as_ref(),
        crate::interfaces::AttributionScope::Project(env.project.slug.clone()),
        env.cx.now,
    );
    record_mention_execution(env, todo, &started.session);
    Some(started.session)
}

fn record_mention_execution(env: &HandoverEnv<'_>, todo: &TodoSlug, session: &SessionRef) {
    let state = match env.workflow.assignment(env.project, todo) {
        Ok(Some(assignment)) => assignment.state,
        _ => String::new(),
    };
    if let Err(err) = Executions::new(env.cx.state).record(Execution {
        project: env.project.slug.clone(),
        todo: todo.clone(),
        role: env.orchestrator_role.clone(),
        session: session.clone(),
        state,
        recovery_sent: false,
        anomaly_raised: false,
    }) {
        tracing::warn!(
            event = "execution_unrecorded",
            project = %env.project.slug,
            todo = %todo,
            error = %err
        );
    }
}

/// Pre-delivery standing and live-refresh gate for retained GitHub mentions
/// (`F-1` current-text/writer verification and `F-2` current standing re-check).
pub(crate) struct RunnerMentionGate<'a> {
    pub(crate) home: &'a Home,
    pub(crate) work: &'a WorkPorts,
    pub(crate) workflow: &'a dyn WorkflowAssignments,
}

enum StandingCheck {
    Waking(ProjectRef),
    Blocked(String),
    Deferred(String),
}

impl RunnerMentionGate<'_> {
    fn check_standing(&self, payload: &MentionPayload) -> StandingCheck {
        let candidate = match Admitted::load(self.home) {
            Ok(candidate) => candidate,
            Err(err) => return StandingCheck::Deferred(format!("configuration unreadable: {err}")),
        };
        if payload.project.is_empty() {
            return StandingCheck::Blocked(format!(
                "GitHub mention for `{}` is missing project identity",
                payload.todo_slug
            ));
        }
        let projects = considered(&candidate.generation);
        let project = projects
            .into_iter()
            .find(|p| p.project.slug.as_str() == payload.project);
        let Some(project) = project else {
            return StandingCheck::Blocked(format!(
                "todo `{}` is not in an active unheld project standing",
                payload.todo_slug
            ));
        };
        if !project.todos {
            return StandingCheck::Blocked(format!(
                "todos module is not active for project `{}`",
                project.project.slug
            ));
        }
        let active = match self.work.pickup.active_unheld_todos(&project.project) {
            Ok(list) => list,
            Err(err) => return StandingCheck::Deferred(format!("active todos unreadable: {err}")),
        };
        let Some(todo) = active.into_iter().find(|t| t.id == payload.todo_id) else {
            return StandingCheck::Blocked(format!(
                "todo `{}` is held, inactive, delivered, or withdrawn",
                payload.todo_slug
            ));
        };
        let standing = match self.workflow.mention_standing(&project.project, &todo.slug) {
            Ok(Some(standing)) => standing,
            Ok(None) => {
                return StandingCheck::Blocked(format!(
                    "todo `{}` is not in a waking standing",
                    todo.slug
                ));
            }
            Err(err) => {
                return StandingCheck::Deferred(format!("mention standing unreadable: {err}"));
            }
        };
        match standing {
            WorkflowMentionStanding::InOrchestratorHands { .. } => {
                StandingCheck::Waking(project.project)
            }
            WorkflowMentionStanding::AwaitingInitialPickup {
                phase,
                kind,
                work_gate_released,
            } => {
                let autostart = match project.config.runner_autostart() {
                    Ok(autostart) => autostart,
                    Err(err) => {
                        return StandingCheck::Deferred(format!(
                            "runner.autostart unreadable: {err}"
                        ));
                    }
                };
                if autostart_admits(&autostart, phase, kind, work_gate_released) {
                    StandingCheck::Waking(project.project)
                } else {
                    StandingCheck::Blocked(format!(
                        "todo `{}` is withheld from pickup by runner.autostart",
                        todo.slug
                    ))
                }
            }
            WorkflowMentionStanding::BlockedOnPrerequisites { .. } => {
                StandingCheck::Blocked(format!(
                    "todo `{}` is waiting on unsatisfied prerequisites",
                    todo.slug
                ))
            }
            WorkflowMentionStanding::ApprovedScheduledTask => StandingCheck::Blocked(format!(
                "todo `{}` is an approved scheduled task",
                todo.slug
            )),
            WorkflowMentionStanding::FinalizedAwaitingIntegration => StandingCheck::Blocked(
                format!("todo `{}` is finalized awaiting integration", todo.slug),
            ),
        }
    }
}

impl MentionDeliveryGate for RunnerMentionGate<'_> {
    fn prepare(&self, payload: &MentionPayload, now: Timestamp) -> MentionGateOutcome {
        let project = match self.check_standing(payload) {
            StandingCheck::Waking(project) => project,
            StandingCheck::Blocked(reason) => return MentionGateOutcome::Blocked { reason },
            StandingCheck::Deferred(reason) => return MentionGateOutcome::Defer { reason },
        };
        match self.work.reflection.refresh_mention(
            &project,
            &payload.todo_id,
            &payload.comment_key,
            now,
        ) {
            Ok(RefreshedMention::Admitted {
                comment_url,
                writers,
                owners_only,
                stripped_body,
            }) => MentionGateOutcome::Ready {
                comment_url,
                writers,
                owners_only,
                stripped_body,
            },
            Ok(RefreshedMention::Withdrawn { reason }) => MentionGateOutcome::Blocked { reason },
            Ok(RefreshedMention::Deferred { reason }) => MentionGateOutcome::Defer { reason },
            Err(err) => MentionGateOutcome::Defer {
                reason: err.to_string(),
            },
        }
    }

    fn standing_allows(&self, payload: &MentionPayload) -> Result<(), String> {
        match self.check_standing(payload) {
            StandingCheck::Waking(_) => Ok(()),
            StandingCheck::Blocked(reason) | StandingCheck::Deferred(reason) => Err(reason),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use instrukt_core::ids::ProjectSlug;
    use std::cell::Cell;

    fn sample_pending(comment_key: &str, effective_at: &str) -> PendingGitHubMention {
        PendingGitHubMention {
            todo_id: "t1".into(),
            todo_slug: TodoSlug::parse("alpha").unwrap(),
            target_label: "issue #1".into(),
            comment_key: comment_key.into(),
            comment_url: "https://github.test/acme/demo/issues/1#issuecomment-1".into(),
            author_login: "alice".into(),
            writers: vec!["alice".into()],
            owners_only: true,
            comment_created_at: "2026-12-05T10:00:00Z".into(),
            effective_at: effective_at.into(),
            stripped_body: "@instruktai-author hi".into(),
            context: None,
            thread_key: "issue:1".into(),
            target_number: 1,
            surface_kind: "issue_comments".into(),
        }
    }

    #[test]
    fn already_enqueued_mention_short_circuits_before_session_resolution_and_handles_atomic_race() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let state = crate::state::RunnerState::new(&home);
        let project = ProjectSlug::parse("demo").unwrap();
        let now: Timestamp = "2026-12-05T10:05:00Z".parse().unwrap();
        let session = SessionRef::parse("t3:s1").unwrap();

        // 1. Fresh mention invokes session resolution and returns Enqueued.
        let resolved = Cell::new(0usize);
        let first = hand_over_one_mention(
            &home,
            &state,
            &project,
            now,
            sample_pending("issue-comment:1", "2026-12-05T10:00:00Z"),
            || {
                resolved.set(resolved.get() + 1);
                Some(session.clone())
            },
        )
        .unwrap();
        assert_eq!(resolved.get(), 1);
        assert_eq!(first.disposition, HandoverDisposition::Enqueued);

        // 2. Typo-edited already-enqueued mention returns AlreadyEnqueued WITHOUT
        //    ever calling resolve_session (no wake, no claim, no rollover).
        let second = hand_over_one_mention(
            &home,
            &state,
            &project,
            now,
            sample_pending("issue-comment:1", "2026-12-05T10:04:00Z"),
            || panic!("resolve_session must never be invoked for an already-enqueued mention"),
        )
        .unwrap();
        assert_eq!(second.disposition, HandoverDisposition::AlreadyEnqueued);
        assert_eq!(second.effective_at, "2026-12-05T10:04:00Z");

        // 3. Concurrent race: another writer enqueues between pre-check and write tx;
        //    atomic defense-in-depth returns AlreadyEnqueued without duplicate retain.
        let raced = hand_over_one_mention(
            &home,
            &state,
            &project,
            now,
            sample_pending("issue-comment:2", "2026-12-05T10:01:00Z"),
            || {
                let id = github_mention::input_id("t1", "issue-comment:2");
                let entry = Entry {
                    id: &id,
                    kind: InputKind::GitHubMention,
                    assignment: None,
                    source_at: Some("2026-12-05T10:00:00Z"),
                    arrived_at: now,
                    intent: Intent::Asap,
                    content: "{}",
                };
                state
                    .write::<_, StateError>(|tx| inputs::retain(tx, &session, &entry))
                    .unwrap();
                Some(session.clone())
            },
        )
        .unwrap();
        assert_eq!(raced.disposition, HandoverDisposition::AlreadyEnqueued);
    }
}
