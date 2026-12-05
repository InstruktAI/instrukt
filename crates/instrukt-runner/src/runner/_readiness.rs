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

struct FailureState {
    stopped: bool,
    recorded: bool,
}

impl FailureFile {
    fn new(recorded: bool) -> Self {
        Self {
            state: Mutex::new(FailureState {
                stopped: false,
                recorded,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, FailureState> {
        match self.state.lock() {
            Ok(state) => state,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    fn is_stopped(&self) -> bool {
        self.lock().stopped
    }

    fn recorded(&self) -> bool {
        self.lock().recorded
    }

    fn record_success(&self, home: &Home, observed: &Arc<ObservedSnapshot>) {
        if self.is_stopped() {
            return;
        }
        if let Err(error) = crate::agents::apply_usage(home, observed) {
            tracing::warn!(event = "readiness_usage_unapplied", %error);
        }
        let mut state = self.lock();
        if !state.stopped && state.recorded && crate::state::worker_state(home, READINESS, None) {
            state.recorded = false;
        }
    }

    fn record_failure(&self, home: &Home, error: &impl std::fmt::Display) {
        let mut state = self.lock();
        if state.stopped {
            return;
        }
        tracing::warn!(event = "readiness_refresh_failed", %error);
        crate::state::worker_state(home, READINESS, Some(&error.to_string()));
        state.recorded = true;
    }

    /// Marks the worker stopped and removes its failure file under lock so no
    /// concurrent or later refresh can recreate it.
    fn stop(&self, home: &Home) {
        let mut state = self.lock();
        state.stopped = true;
        ended(home);
        state.recorded = false;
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
        readiness: Box<dyn Readiness>,
        clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    ) -> std::io::Result<Self> {
        Self::start_with(home, readiness, clock, instrukt_core::process::on_stop)
    }

    fn start_with(
        home: &Home,
        mut readiness: Box<dyn Readiness>,
        clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
        register_stop: impl FnOnce(Box<dyn Fn() + Send + Sync>) -> std::io::Result<()>,
    ) -> std::io::Result<Self> {
        let home = home.clone();
        // An earlier process's failure file is cleared by the first refresh
        // that succeeds, or by a stop before one does.
        let failures = Arc::new(FailureFile::new(true));
        // A stop by SIGINT or SIGTERM marks the worker stopped, removes its
        // failure file, and revokes the kept token before the process ends.
        let stopper = readiness.stopper();
        let stopping_home = home.clone();
        let stopping_failures = Arc::clone(&failures);
        register_stop(Box::new(move || {
            stopping_failures.stop(&stopping_home);
            stopper();
        }))?;
        let (wake, wakes) = mpsc::sync_channel::<()>(1);
        let handle = std::thread::Builder::new()
            .name("readiness".into())
            .spawn(move || {
                refresh_with(&home, readiness.as_mut(), &*clock, &failures);
                while !failures.is_stopped() && wakes.recv().is_ok() {
                    refresh_with(&home, readiness.as_mut(), &*clock, &failures);
                }
                drop(readiness);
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
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::time::Duration;

    use instrukt_core::home::Home;
    use jiff::Timestamp;

    use super::{READINESS, Worker};
    use crate::runtime::{NativeCause, ObservedSnapshot, Readiness, RuntimeError};
    use crate::state::read_worker_failures;

    const WAIT: Duration = Duration::from_secs(5);

    fn clock() -> Arc<dyn Fn() -> Timestamp + Send + Sync> {
        Arc::new(|| Timestamp::UNIX_EPOCH)
    }

    fn unavailable() -> RuntimeError {
        RuntimeError::Unavailable {
            cause: NativeCause::ServerNotRunning,
        }
    }

    /// Hand-written `Readiness` double with channel gates on chosen refresh
    /// calls and on `Drop` so tests deterministically observe the state after
    /// an in-flight `refresh()` completes and before the worker thread's own
    /// trailing `ended()` runs.
    struct ControlledReadiness {
        fail_first_immediately: bool,
        calls: Arc<AtomicUsize>,
        stopped: Arc<AtomicBool>,
        entered_in_flight: Sender<()>,
        release_in_flight: Receiver<()>,
        settled: Sender<()>,
        release_settle: Receiver<()>,
    }

    impl Readiness for ControlledReadiness {
        fn refresh(
            &mut self,
            _home: &Home,
            _clock: &dyn Fn() -> Timestamp,
        ) -> Result<Arc<ObservedSnapshot>, RuntimeError> {
            let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            let gated_call = if self.fail_first_immediately { 2 } else { 1 };
            if call == gated_call {
                let _ = self.entered_in_flight.send(());
                let _ = self.release_in_flight.recv();
                return Err(unavailable());
            }
            if call > gated_call {
                // On unfixed code, a queued wake enters a subsequent refresh
                // after the gated refresh finished its Err branch.
                let _ = self.settled.send(());
                let _ = self.release_settle.recv();
                return Err(unavailable());
            }
            Err(unavailable())
        }

        fn stopper(&self) -> Box<dyn Fn() + Send + Sync> {
            let stopped = Arc::clone(&self.stopped);
            Box::new(move || {
                stopped.store(true, Ordering::SeqCst);
            })
        }
    }

    impl Drop for ControlledReadiness {
        fn drop(&mut self) {
            // On fixed code, the worker exits the loop after the gated refresh
            // returns and drops readiness before any trailing `ended(&home)`.
            let _ = self.settled.send(());
            let _ = self.release_settle.recv();
        }
    }

    fn readiness_failure_present(home: &Home) -> bool {
        read_worker_failures(home)
            .unwrap()
            .iter()
            .any(|row| row.worker == READINESS)
    }

    #[test]
    fn in_flight_refresh_failure_after_stop_hook_leaves_no_failure_file() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let calls = Arc::new(AtomicUsize::new(0));
        let stopped = Arc::new(AtomicBool::new(false));
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let (settled_tx, settled_rx) = mpsc::channel();
        let (release_settle_tx, release_settle_rx) = mpsc::channel();

        let mut stop_hook = None;
        let worker = Worker::start_with(
            &home,
            Box::new(ControlledReadiness {
                fail_first_immediately: false,
                calls: Arc::clone(&calls),
                stopped: Arc::clone(&stopped),
                entered_in_flight: entered_tx,
                release_in_flight: release_rx,
                settled: settled_tx,
                release_settle: release_settle_rx,
            }),
            clock(),
            |hook| {
                stop_hook = Some(hook);
                Ok(())
            },
        )
        .unwrap();

        entered_rx
            .recv_timeout(WAIT)
            .expect("first refresh should be in flight");

        // Run the registered SIGINT/SIGTERM stop hook while refresh is in flight.
        stop_hook.unwrap()();
        assert!(stopped.load(Ordering::SeqCst));

        // Queue a wake and release the in-flight refresh to fail after stop.
        worker.wake();
        release_tx.send(()).unwrap();
        settled_rx
            .recv_timeout(WAIT)
            .expect("worker should settle after in-flight refresh returns");

        // Observe disk state BEFORE `Worker::drop` / trailing `ended()` runs.
        let failing = readiness_failure_present(&home);
        let total_calls = calls.load(Ordering::SeqCst);

        // Unblock teardown cleanly before asserting so a failure never hangs Drop.
        drop(release_settle_tx);
        drop(worker);

        assert!(
            !failing,
            "an in-flight refresh failing after the stop hook must not recreate the readiness failure file"
        );
        assert_eq!(
            total_calls, 1,
            "a wake queued after the stop hook must not start another refresh"
        );
    }

    #[test]
    fn stop_hook_clears_existing_failure_file_and_blocks_in_flight_recreation() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let calls = Arc::new(AtomicUsize::new(0));
        let stopped = Arc::new(AtomicBool::new(false));
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let (settled_tx, settled_rx) = mpsc::channel();
        let (release_settle_tx, release_settle_rx) = mpsc::channel();

        let mut stop_hook = None;
        let worker = Worker::start_with(
            &home,
            Box::new(ControlledReadiness {
                fail_first_immediately: true,
                calls: Arc::clone(&calls),
                stopped: Arc::clone(&stopped),
                entered_in_flight: entered_tx,
                release_in_flight: release_rx,
                settled: settled_tx,
                release_settle: release_settle_rx,
            }),
            clock(),
            |hook| {
                stop_hook = Some(hook);
                Ok(())
            },
        )
        .unwrap();

        // Wake the worker so the second refresh enters after the first has
        // finished writing its failure file.
        worker.wake();
        entered_rx
            .recv_timeout(WAIT)
            .expect("second refresh should be in flight after first failed");
        assert!(
            readiness_failure_present(&home),
            "first failed refresh must have written the readiness failure file"
        );

        // Stop hook clears the existing failure file immediately without waiting
        // on the blocked second refresh.
        stop_hook.unwrap()();
        assert!(stopped.load(Ordering::SeqCst));
        let failing_right_after_stop = readiness_failure_present(&home);

        // Release the in-flight second refresh to return Err after stop.
        worker.wake();
        release_tx.send(()).unwrap();
        settled_rx
            .recv_timeout(WAIT)
            .expect("worker should settle after second refresh returns");

        let failing_after_in_flight_err = readiness_failure_present(&home);
        let total_calls = calls.load(Ordering::SeqCst);

        drop(release_settle_tx);
        drop(worker);

        assert!(
            !failing_right_after_stop,
            "stop hook must remove an existing readiness failure file immediately"
        );
        assert!(
            !failing_after_in_flight_err,
            "in-flight refresh returning Err after stop must not recreate the cleared failure file"
        );
        assert_eq!(total_calls, 2);
    }
}
