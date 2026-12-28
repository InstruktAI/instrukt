//! The runtime's readiness, kept by the runner off every start path: one
//! refresh when the runner starts and one on each of its wakes, on a thread
//! of its own. A start reads the last snapshot a refresh published and never
//! waits on one in progress. The `readiness` failure file lives as long as
//! the worker: written by a failed refresh, removed by the next success and
//! when the worker ends, a stop by SIGINT or SIGTERM included, which also
//! revokes the kept token without touching the state database's writer lock
//! (`Home::writer_lock_file`).

use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;

use instrukt_core::home::Home;
use jiff::Timestamp;

use crate::runtime::{ObservedSnapshot, Readiness};

/// The worker's name in its failure file and `instrukt events status`.
const READINESS: &str = "readiness";

/// Coordinates the `readiness` failure file between the worker thread and a
/// catchable stop (`SIGINT`/`SIGTERM`) without holding a lock across blocking
/// refresh I/O or touching the state database's writer lock.
struct FailureFile {
    state: Mutex<FailureState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailureAction {
    None,
    WriteFailure,
    ClearFailure,
}

struct FailureState {
    stopped: bool,
    recorded: bool,
}

impl FailureState {
    fn new(recorded: bool) -> Self {
        Self {
            stopped: false,
            recorded,
        }
    }

    fn is_stopped(&self) -> bool {
        self.stopped
    }

    fn recorded(&self) -> bool {
        self.recorded
    }

    fn on_failure(&mut self) -> FailureAction {
        if self.stopped {
            return FailureAction::None;
        }
        self.recorded = true;
        FailureAction::WriteFailure
    }

    fn on_success(&self) -> FailureAction {
        if !self.stopped && self.recorded {
            FailureAction::ClearFailure
        } else {
            FailureAction::None
        }
    }

    fn mark_cleared(&mut self) {
        self.recorded = false;
    }

    fn on_stop(&mut self) -> FailureAction {
        self.stopped = true;
        self.recorded = false;
        FailureAction::ClearFailure
    }
}

impl FailureFile {
    fn new(recorded: bool) -> Self {
        Self {
            state: Mutex::new(FailureState::new(recorded)),
        }
    }

    fn lock(&self) -> MutexGuard<'_, FailureState> {
        match self.state.lock() {
            Ok(state) => state,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    fn is_stopped(&self) -> bool {
        self.lock().is_stopped()
    }

    fn recorded(&self) -> bool {
        self.lock().recorded()
    }

    fn record_success(&self, home: &Home, observed: &Arc<ObservedSnapshot>) {
        if self.is_stopped() {
            return;
        }
        match crate::agents::apply_usage(home, observed) {
            Ok(0) => {}
            Ok(_) => crate::transport::announce(home, observed.at),
            Err(error) => tracing::warn!(event = "readiness_usage_unapplied", %error),
        }
        let mut state = self.lock();
        if state.on_success() == FailureAction::ClearFailure
            && crate::state::worker_state(home, READINESS, None)
        {
            state.mark_cleared();
        }
    }

    fn record_failure(&self, home: &Home, error: &impl std::fmt::Display) {
        let mut state = self.lock();
        if state.on_failure() == FailureAction::WriteFailure {
            tracing::warn!(event = "readiness_refresh_failed", %error);
            crate::state::worker_state(home, READINESS, Some(&error.to_string()));
        }
    }

    /// Marks the worker stopped and removes its failure file under lock so no
    /// concurrent or later refresh can recreate it.
    fn stop(&self, home: &Home) {
        let mut state = self.lock();
        if state.on_stop() == FailureAction::ClearFailure {
            ended(home);
        }
    }
}

fn refresh_with(
    home: &Home,
    readiness: &mut dyn Readiness,
    clock: &dyn Fn() -> Timestamp,
    failures: &FailureFile,
) {
    if failures.is_stopped() {
        return;
    }
    match readiness.refresh(home, clock) {
        Ok(observed) => failures.record_success(home, &observed),
        Err(error) => failures.record_failure(home, &error),
    }
}

/// Refreshes `readiness` at `now`. A refresh that fails keeps the last
/// snapshot published and records its failure file until a refresh succeeds;
/// a successful one applies the snapshot's usage windows once. `recorded`
/// says whether this process left a failure file (or found one it must clear
/// on its first success).
pub(crate) fn refresh(
    home: &Home,
    readiness: &mut dyn Readiness,
    clock: &dyn Fn() -> Timestamp,
    recorded: &mut bool,
) {
    let failures = FailureFile::new(*recorded);
    refresh_with(home, readiness, clock, &failures);
    *recorded = failures.recorded();
}

/// Removes the `readiness` worker's failure file: its worker is gone.
pub(crate) fn ended(home: &Home) {
    crate::state::worker_state(home, READINESS, None);
}

/// Runs [`FailureFile::stop`] when the stop hook finishes (including if
/// `stopper()` panics), so token revocation completes before failure-file
/// cleanup marks the worker stopped.
struct StopGuard<'a> {
    failures: &'a FailureFile,
    home: &'a Home,
}

impl Drop for StopGuard<'_> {
    fn drop(&mut self) {
        self.failures.stop(self.home);
    }
}

/// The runner's readiness thread.
pub(crate) struct Worker {
    wake: Option<SyncSender<()>>,
    handle: Option<JoinHandle<()>>,
}

impl Worker {
    /// Starts the thread: it refreshes at once, then on each [`Worker::wake`].
    /// It ends when the worker is dropped, revoking its token.
    pub(crate) fn start(
        home: &Home,
        mut readiness: Box<dyn Readiness>,
        clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    ) -> std::io::Result<Self> {
        let home = home.clone();
        // An earlier process's failure file is cleared by the first refresh
        // that succeeds, or by a stop before one does.
        let failures = Arc::new(FailureFile::new(true));
        // A stop by SIGINT or SIGTERM revokes the kept token first, then marks
        // the worker stopped and removes its failure file under lock so no
        // concurrent or later refresh can recreate it before the process ends.
        let stopper: Arc<dyn Fn() + Send + Sync> = Arc::from(readiness.stopper());
        let ending = Arc::clone(&stopper);
        let stopping_home = home.clone();
        let stopping_failures = Arc::clone(&failures);
        instrukt_core::process::on_stop(Box::new(move || {
            let _stop_failures = StopGuard {
                failures: &stopping_failures,
                home: &stopping_home,
            };
            stopper();
        }))?;
        let (wake, wakes) = mpsc::sync_channel::<()>(1);
        let handle = std::thread::Builder::new()
            .name("readiness".into())
            .spawn(move || {
                refresh_with(&home, readiness.as_mut(), &*clock, &failures);
                while wakes.recv().is_ok() {
                    refresh_with(&home, readiness.as_mut(), &*clock, &failures);
                }
                // The runner's other parts can still hold the kept token.
                ending();
                failures.stop(&home);
            })?;
        Ok(Self {
            wake: Some(wake),
            handle: Some(handle),
        })
    }

    /// Asks for a refresh; one already asked for and not begun covers it.
    pub(crate) fn wake(&self) {
        if let Some(wake) = &self.wake
            && let Err(TrySendError::Disconnected(())) = wake.try_send(())
        {
            tracing::warn!(event = "readiness_worker_gone");
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        drop(self.wake.take());
        if let Some(handle) = self.handle.take()
            && handle.join().is_err()
        {
            tracing::error!(event = "readiness_worker_panicked");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{FailureAction, FailureState};

    #[test]
    fn failure_after_stop_is_suppressed() {
        let mut state = FailureState::new(true);
        assert_eq!(state.on_stop(), FailureAction::ClearFailure);
        assert!(state.is_stopped());
        assert!(!state.recorded());
        assert_eq!(state.on_failure(), FailureAction::None);
        assert!(!state.recorded());
        assert_eq!(state.on_success(), FailureAction::None);
    }

    #[test]
    fn stop_clears_recorded_failure_and_blocks_later_writes() {
        let mut state = FailureState::new(false);
        assert_eq!(state.on_failure(), FailureAction::WriteFailure);
        assert!(state.recorded());
        assert_eq!(state.on_stop(), FailureAction::ClearFailure);
        assert!(state.is_stopped());
        assert!(!state.recorded());
        assert_eq!(state.on_failure(), FailureAction::None);
    }

    #[test]
    fn success_clears_recorded_failure_once_while_running() {
        let mut state = FailureState::new(true);
        assert_eq!(state.on_success(), FailureAction::ClearFailure);
        state.mark_cleared();
        assert!(!state.recorded());
        assert_eq!(state.on_success(), FailureAction::None);

        assert_eq!(state.on_failure(), FailureAction::WriteFailure);
        assert_eq!(state.on_success(), FailureAction::ClearFailure);
    }
}
