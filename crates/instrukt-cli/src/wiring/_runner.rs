//! The runner's implementations work consumes (`instrukt_runner`) and the
//! CLI-composed screening port for outside contribution intake.

use std::sync::Arc;
use std::time::{Duration, Instant};

use instrukt_core::config::inspect_global_screening;
use instrukt_core::home::Home;
use instrukt_outside::{CallMeter, CallerWait, Gate, Report};
use instrukt_runner::event_log::DbEventLog;
use instrukt_runner::events::EventLog;
use instrukt_runner::interfaces::{
    AssessCallVerdict, ContributionScreening, ScreenVerdict, ScreeningUnsafeReason,
};
use instrukt_runner::state::RunnerState;
use instrukt_screening::{
    CallOutcome, SafeOutcome, UnsafeCause, call_async_metered, is_safe_metered,
};

use crate::context::Ctx;

/// The event log in the state database that work's finalize-ready stamp
/// appends `workflow.finalized` to, in the stamp's own transaction. Always
/// wired: the event lands in the log; `runner.runtime` governs whether a
/// standing agent reacts to it.
pub(super) fn event_log(ctx: &Ctx) -> anyhow::Result<Option<Arc<dyn EventLog>>> {
    Ok(Some(Arc::new(DbEventLog::new(
        RunnerState::new(&ctx.home),
        ctx.clock.now(),
    ))))
}

/// CLI-wired screening and capability-free assessment port backed by
/// `instrukt_screening` and the host `Gate`.
pub(super) fn contribution_screening(ctx: &Ctx) -> Arc<dyn ContributionScreening> {
    let clock = ctx.clock.shared();
    let gate = Gate::new(clock, Arc::new(Instant::now), Report::log());
    Arc::new(CliContributionScreening {
        home: ctx.home.clone(),
        gate,
    })
}

struct CliContributionScreening {
    home: Home,
    gate: Gate,
}

impl ContributionScreening for CliContributionScreening {
    fn screen(&self, text: &str, meter: &CallMeter, caller: &str) -> ScreenVerdict {
        let admission = match inspect_global_screening(&self.home) {
            Ok(admission) => admission,
            Err(err) => return ScreenVerdict::Refused(err.to_string()),
        };
        match is_safe_metered(
            &admission,
            text,
            &self.gate,
            meter,
            caller,
            CallerWait::Within(Duration::ZERO),
            &|| false,
        ) {
            Ok(SafeOutcome::Safe) => ScreenVerdict::Safe,
            Ok(SafeOutcome::Unsafe { reason, cause }) => ScreenVerdict::Unsafe(match cause {
                UnsafeCause::Flagged => ScreeningUnsafeReason::Flagged {
                    model_reason: reason,
                },
                _ => ScreeningUnsafeReason::Indeterminate,
            }),
            Ok(SafeOutcome::Waiting(wait)) => ScreenVerdict::Waiting(wait.to_string()),
            Ok(SafeOutcome::Refused(refusal)) => ScreenVerdict::Refused(refusal.to_string()),
            Ok(SafeOutcome::Stopped) => ScreenVerdict::Stopped,
            Err(defect) => ScreenVerdict::Defect(defect.to_string()),
        }
    }

    fn assess(
        &self,
        prompt: &str,
        max_tokens: u32,
        meter: &CallMeter,
        caller: &str,
    ) -> AssessCallVerdict {
        let admission = match inspect_global_screening(&self.home) {
            Ok(admission) => admission,
            Err(err) => return AssessCallVerdict::Refused(err.to_string()),
        };
        let outcome = instrukt_outside::runtime::block_on(call_async_metered(
            &admission,
            prompt,
            Some(max_tokens),
            &self.gate,
            Some((meter, caller)),
            CallerWait::Within(Duration::ZERO),
            &|| false,
        ));
        let outcome = match outcome {
            Ok(inner) => inner,
            Err(err) => return AssessCallVerdict::Defect(format!("async runtime error: {err}")),
        };
        match outcome {
            Ok(CallOutcome::Answered(answer)) => AssessCallVerdict::Answered(answer),
            Ok(CallOutcome::Refused(refusal)) => AssessCallVerdict::Refused(refusal.to_string()),
            Ok(CallOutcome::Waiting(wait)) => AssessCallVerdict::Waiting(wait.to_string()),
            Ok(CallOutcome::Stopped) => AssessCallVerdict::Stopped,
            Err(defect) => AssessCallVerdict::Defect(defect.to_string()),
        }
    }
}
