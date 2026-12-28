//! What a process that goes on remembers about issuing tokens.
use std::time::Duration;

use instrukt_outside::{Attempted, Backoff, Extent, Gate, Key, Reason, Settings, Tried};
use instrukt_runtime::{NativeCause, RuntimeError};

use super::_rpc::CommandFailure;
use super::refused;

/// The pause after a token issue that timed out, and the longest one.
const FIRST_PAUSE: Duration = Duration::from_secs(10);
const LONGEST_PAUSE: Duration = Duration::from_secs(60);

/// How the tokens of one process are issued. T3's command line issues every
/// token, whatever its scope, so one that did not finish in time says the
/// next will not either: with a gate, nothing is started again until its
/// pause is over. A one-shot command has no gate and always tries.
#[derive(Clone, Default)]
pub(crate) struct Issuing(Option<Gate>);

impl Issuing {
    pub(crate) fn through(gate: Gate) -> Self {
        Self(Some(gate))
    }

    pub(super) fn attempt<T>(
        &self,
        operation: &'static str,
        issue: impl FnOnce() -> Result<T, CommandFailure>,
    ) -> Result<T, RuntimeError> {
        let Some(gate) = &self.0 else {
            return issue().map_err(|failure| failure.of(operation));
        };
        let backoff = Backoff::new(FIRST_PAUSE, LONGEST_PAUSE)
            .map_err(|_| refused("invalid pause between token issues"))?;
        let settings = Settings {
            backoff,
            ..Settings::default()
        };
        let answer = gate.attempt(
            &Key::new("t3", ["token issue"]),
            &settings,
            || match issue() {
                Ok(issued) => Tried::Done(issued),
                Err(CommandFailure::Timeout) => Tried::Unavailable(
                    instrukt_outside::Unavailable {
                        reason: Reason::TimedOut,
                        extent: Extent::Scope,
                        named: None,
                    },
                    CommandFailure::Timeout,
                ),
                Err(failure) => Tried::Defect(failure),
            },
        );
        match answer {
            Attempted::Done(issued) => Ok(issued),
            Attempted::Defect(failure)
            | Attempted::Wait {
                error: Some(failure),
                ..
            } => Err(failure.of(operation)),
            Attempted::Wait { error: None, .. } => Err(RuntimeError::Unavailable {
                cause: NativeCause::CommandFailed {
                    operation,
                    category: "waiting after a timeout",
                },
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use instrukt_outside::{Gate, Report};
    use jiff::Timestamp;

    use super::super::_rpc::CommandFailure;
    use super::Issuing;

    #[test]
    fn a_timed_out_issue_is_tried_again_only_after_its_pause() {
        let monotonic = Arc::new(Mutex::new(Instant::now()));
        let source = Arc::clone(&monotonic);
        let issuing = Issuing::through(Gate::new(
            Arc::new(|| Timestamp::UNIX_EPOCH),
            Arc::new(move || *source.lock().unwrap()),
            Report::log(),
        ));
        assert!(
            issuing
                .attempt::<()>("read", || Err(CommandFailure::Timeout))
                .is_err()
        );
        assert!(
            issuing.attempt("operate", || Ok(())).is_err(),
            "the pause holds whatever the token's scope"
        );
        *monotonic.lock().unwrap() += Duration::from_secs(10);
        assert!(issuing.attempt("operate", || Ok(())).is_ok());
    }

    #[test]
    fn an_issue_t3_refuses_is_tried_again_at_once() {
        let issuing = Issuing::through(Gate::new(
            Arc::new(|| Timestamp::UNIX_EPOCH),
            Arc::new(Instant::now),
            Report::log(),
        ));
        assert!(
            issuing
                .attempt::<()>("read", || Err(CommandFailure::Exit))
                .is_err()
        );
        assert!(issuing.attempt("read", || Ok(())).is_ok());
    }
}
