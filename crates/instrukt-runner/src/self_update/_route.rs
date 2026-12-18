//! Wake routing, bounded maintenance-worker handoff, and destination admission
//! for self-update passes (`project/instrukt/spec/domain/runner`).

use std::time::{Duration, Instant};

use instrukt_core::config::{Admitted, Env, ReleaseChannel};
use instrukt_core::home::Home;
use jiff::Timestamp;

use super::_checkout;
use super::_install::{self, InstallDestination};
use super::_poll;
use super::_state::{read_state, redact_error};
use super::{PassContext, acquire_self_update_lock, execute_pass_on_destination};

/// Execution mode of one serialized self-update pass.
///
/// The mode determines whether local canonical `main` admission is permitted,
/// making a launch-refusal fallback with local-build admission unrepresentable.
#[derive(Clone, Copy)]
pub(super) enum PassMode<'a> {
    /// Inline or deferred runner pass (`instrukt tick`, `instrukt run`, or
    /// `instrukt run --service`). `admitted` is `Some` when local `edge`
    /// evaluation is permitted on this pass, or `None` for published-only
    /// inline passes.
    Inline {
        from_service: bool,
        admitted: Option<&'a Admitted>,
    },
    /// Finite maintenance worker (`instrukt tick --self-update`) that yields
    /// to any live `instrukt run` or `instrukt run --service` holder.
    MaintenanceWorker { admitted: &'a Admitted },
    /// Published-only fallback after a definite maintenance-worker launch
    /// refusal; never carries local-build admission and preserves `reason` as
    /// an install preflight obstruction on no-change outcomes.
    LaunchRefusalFallback { reason: &'a str },
}

impl<'a> PassMode<'a> {
    pub(super) fn is_from_service(self) -> bool {
        matches!(
            self,
            Self::Inline {
                from_service: true,
                ..
            }
        )
    }

    pub(super) fn is_worker(self) -> bool {
        matches!(self, Self::MaintenanceWorker { .. })
    }

    pub(super) fn admitted_for_local_edge(self) -> Option<&'a Admitted> {
        match self {
            Self::Inline { admitted, .. } => admitted,
            Self::MaintenanceWorker { admitted } => Some(admitted),
            Self::LaunchRefusalFallback { .. } => None,
        }
    }

    pub(super) fn launch_refusal_reason(self) -> Option<&'a str> {
        match self {
            Self::LaunchRefusalFallback { reason } => Some(reason),
            Self::Inline { .. } | Self::MaintenanceWorker { .. } => None,
        }
    }
}

pub(super) struct PassOptions<'a> {
    pub gate: Option<&'a instrukt_outside::Gate>,
    pub mode: PassMode<'a>,
    pub clock: &'a (dyn Fn() -> Timestamp + Sync),
}

/// Minute wake window used to bound maintenance worker startup wait.
const MINUTE_WAKE_WINDOW: Duration = Duration::from_secs(60);

/// Time reserved for ordinary tick teardown after launching maintenance.
const WAKE_TEARDOWN_RESERVE: Duration = Duration::from_secs(5);

/// Maximum monotonic time a tick may wait for maintenance worker startup.
const MAX_LAUNCH_WAIT: Duration = Duration::from_secs(5);

pub(crate) fn maintenance_launch_budget(tick_started: Instant) -> Duration {
    MINUTE_WAKE_WINDOW
        .saturating_sub(WAKE_TEARDOWN_RESERVE)
        .saturating_sub(tick_started.elapsed())
        .min(MAX_LAUNCH_WAIT)
}

/// Resolves the admitted installation destination for `home` and `env`, logging
/// any refusal at `WARN` and returning `None` when the pass should skip.
pub(super) fn resolve_destination_or_skip(home: &Home, env: &Env) -> Option<InstallDestination> {
    match _install::resolve_install_destination(home, env) {
        Ok(Some(dest)) => Some(dest),
        Ok(None) => None,
        Err(reason) => {
            tracing::warn!(event = "self_update_target_refused", reason = %reason);
            None
        }
    }
}

/// Single post-lock wake routing entry for `instrukt tick`:
/// - `stable` and hosts with no possible registered checkout stay inline on
///   published-only execution,
/// - `edge` hosts with registered projects hand the whole due pass to one
///   finite maintenance worker within the bounded startup budget,
/// - definite launch refusal falls back to published-only execution through
///   the single coordinator under `self-update.lock` while preserving the
///   preflight obstruction on no-change,
/// - uncertain launch submission reports the uncertainty without a second
///   launch, fallback race, or state write.
pub(crate) fn tick_route_pass(
    cx: &PassContext<'_>,
    admitted: &Admitted,
    tick_started: Instant,
    launcher: Option<&dyn Fn(Duration) -> crate::runner::LaunchOutcome>,
) {
    let Some(destination) = resolve_destination_or_skip(cx.home, cx.env) else {
        return;
    };

    let edge_with_projects = cx.config.release_channel().ok() == Some(ReleaseChannel::Edge)
        && _checkout::may_have_adopted_checkout(admitted);
    if !edge_with_projects {
        let _restart = execute_pass_on_destination(
            cx,
            &destination,
            &PassOptions {
                gate: None,
                mode: PassMode::Inline {
                    from_service: false,
                    admitted: None,
                },
                clock: &|| cx.now,
            },
        );
        return;
    }

    // Local-only nonblocking busy and due check to avoid launching a worker
    // when an active pass already holds the lock or nothing is due yet.
    // Performs zero network I/O, Git I/O, or state writes.
    let Some(peek_lock) = acquire_self_update_lock(cx.home, "tick_route_peek") else {
        return;
    };
    drop(peek_lock);
    if let Ok(Some(state)) = read_state(cx.home) {
        if state.pending_convergence.is_some() {
            return;
        }
        if let Ok(api_url) = cx.config.github_api_url() {
            let api_base = api_url.trim().trim_end_matches('/');
            if !_poll::poll_is_due(&state, ReleaseChannel::Edge, api_base, cx.now) {
                return;
            }
        }
    }

    let budget = maintenance_launch_budget(tick_started);
    let outcome = if budget.is_zero() {
        crate::runner::LaunchOutcome::Refused("no startup budget remaining in minute wake".into())
    } else if let Some(launch) = launcher {
        launch(budget)
    } else {
        crate::runner::LaunchOutcome::Refused("maintenance launcher unavailable".into())
    };

    match outcome {
        crate::runner::LaunchOutcome::Started(worker) => {
            tracing::info!(event = "self_update_maintenance_launched", ?worker);
        }
        crate::runner::LaunchOutcome::Uncertain(reason) => {
            let redacted = redact_error(&reason);
            tracing::warn!(
                event = "self_update_maintenance_launch_uncertain",
                reason = %redacted,
            );
        }
        crate::runner::LaunchOutcome::Refused(reason) => {
            let redacted = redact_error(&reason);
            tracing::warn!(
                event = "self_update_maintenance_launch_refused",
                reason = %redacted,
            );
            let _restart = execute_pass_on_destination(
                cx,
                &destination,
                &PassOptions {
                    gate: None,
                    mode: PassMode::LaunchRefusalFallback { reason: &redacted },
                    clock: &|| cx.now,
                },
            );
        }
    }
}

/// Executes one finite self-update maintenance pass (`instrukt tick --self-update`)
/// without acquiring `state/runner.lock`, yielding to any live `instrukt run` or
/// `instrukt run --service` holder at entry and before replacement.
pub(crate) fn maintenance_pass(
    home: &Home,
    admitted: &Admitted,
    env: &Env,
    company: Option<&dyn crate::interfaces::CompanyPorts>,
    meter: Option<&instrukt_outside::CallMeter>,
    clock: &(dyn Fn() -> Timestamp + Sync),
) {
    let Some(destination) = resolve_destination_or_skip(home, env) else {
        return;
    };
    let cx = PassContext {
        home,
        config: admitted.global(),
        env,
        company,
        meter,
        now: clock(),
    };
    let _restart = execute_pass_on_destination(
        &cx,
        &destination,
        &PassOptions {
            gate: None,
            mode: PassMode::MaintenanceWorker { admitted },
            clock,
        },
    );
}

/// Executes one off-loop self-update pass from `instrukt run` / `instrukt run --service`
/// with full home admission (`admitted`) and current clock. Never vetoed by the
/// live-holder takeover guard that applies only to maintenance workers.
pub(crate) fn execute_deferred_pass(
    cx: &PassContext<'_>,
    admitted: &Admitted,
    gate: Option<&instrukt_outside::Gate>,
    from_service: bool,
    clock: &(dyn Fn() -> Timestamp + Sync),
) -> bool {
    let Some(destination) = resolve_destination_or_skip(cx.home, cx.env) else {
        return false;
    };
    execute_pass_on_destination(
        cx,
        &destination,
        &PassOptions {
            gate,
            mode: PassMode::Inline {
                from_service,
                admitted: Some(admitted),
            },
            clock,
        },
    )
}
