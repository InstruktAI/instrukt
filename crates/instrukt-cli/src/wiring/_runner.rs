//! The runner's implementations work consumes (`instrukt_runner`). Owned
//! by the runner builder in wave 3.

use std::sync::Arc;
use std::time::Duration;

use instrukt_outside::CallerWait;
use instrukt_runner::event_log::DbEventLog;
use instrukt_runner::events::EventLog;
use instrukt_runner::interfaces::{ScreeningOutcome, ScreeningRequest, TextScreening};
use instrukt_runner::state::RunnerState;
use instrukt_screening::{SafeOutcome, is_safe_async_metered};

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

/// Stateless untrusted-text screening adapter backed by `instrukt_screening`
/// and the machine's current global screening admission.
pub(super) fn text_screening() -> Arc<dyn TextScreening> {
    Arc::new(GlobalTextScreening)
}

struct GlobalTextScreening;

impl TextScreening for GlobalTextScreening {
    fn screen(&self, request: ScreeningRequest<'_>) -> ScreeningOutcome {
        if (request.stop)() {
            return ScreeningOutcome::Unsettled("screening stopped before start".into());
        }
        let admission = match instrukt_core::config::inspect_global_screening(request.home) {
            Ok(admission) => admission,
            Err(error) => return ScreeningOutcome::Unsettled(error.to_string()),
        };
        let outcome = instrukt_outside::runtime::block_on(async {
            let call = is_safe_async_metered(
                &admission,
                request.text,
                request.gate,
                request.meter,
                request.caller,
                CallerWait::Within(Duration::ZERO),
                request.stop,
            );
            let wait_stop = async {
                loop {
                    if (request.stop)() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            };
            tokio::select! {
                res = tokio::time::timeout(request.timeout, call) => match res {
                    Ok(inner) => inner,
                    Err(_) => Ok(SafeOutcome::Stopped),
                },
                () = wait_stop => Ok(SafeOutcome::Stopped),
            }
        });
        match outcome {
            Ok(Ok(SafeOutcome::Safe)) => ScreeningOutcome::Safe,
            Ok(Ok(SafeOutcome::Unsafe { .. })) => ScreeningOutcome::Unsafe,
            Ok(Ok(SafeOutcome::Refused(refusal))) => {
                ScreeningOutcome::Unsettled(refusal.to_string())
            }
            Ok(Ok(SafeOutcome::Waiting(wait))) => ScreeningOutcome::Unsettled(wait.to_string()),
            Ok(Ok(SafeOutcome::Stopped)) => {
                ScreeningOutcome::Unsettled("screening stopped or exceeded pass deadline".into())
            }
            Ok(Err(defect)) => ScreeningOutcome::Unsettled(defect.to_string()),
            Err(error) => {
                ScreeningOutcome::Unsettled(format!("async runtime unavailable: {error}"))
            }
        }
    }
}
