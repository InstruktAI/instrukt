//! The runtime's report of runs that end on their quota, kept by the runner
//! on a thread of its own (`agent-selection`, "An account that runs out").
//! What it reports is recorded and announced at once; the reaction is the
//! consumers' (`reselection`). A report that breaks off is started again on
//! the runner's next wake, and its failure file lives until it reports again.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::thread::JoinHandle;

use instrukt_core::home::Home;
use jiff::Timestamp;

use crate::interfaces::SessionBindings;
use crate::runtime::{CapacityOutcome, CapacityReport, RuntimeAdapter};
use crate::sessions::SessionsError;

/// The worker's name in its failure file and `instrukt events status`.
const NAME: &str = "quota-watch";

/// What the watch records with.
struct Recorder {
    home: Home,
    adapter: Arc<dyn RuntimeAdapter>,
    work: Option<Arc<dyn SessionBindings>>,
    clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
}

impl Recorder {
    fn exhausted(&self, session: &instrukt_core::ids::SessionRef, outcome: &CapacityOutcome) {
        let now = (self.clock)();
        let runtime = self.adapter.runtime_name();
        match crate::agents::record_capacity(&self.home, runtime, session, outcome, now) {
            Ok(_) => crate::transport::announce(&self.home, now),
            Err(error) => {
                tracing::warn!(event = "quota_watch_unrecorded", %session, %error);
            }
        }
    }

    /// Runs that ended while nothing was reported: each session that drives a
    /// todo is read once. Every other session is read where it is delivered to.
    fn catch_up(&self) {
        let sessions = match self.work.as_ref().map(|work| work.role_sessions()) {
            Some(Ok(sessions)) => sessions,
            Some(Err(error)) => {
                tracing::warn!(event = "quota_watch_sessions_unread", %error);
                return;
            }
            None => return,
        };
        let now = (self.clock)();
        for held in sessions {
            if held.session.runtime.as_str() == self.adapter.runtime_name()
                && let Err(error) = self.read(&held.session, now)
            {
                tracing::warn!(event = "quota_watch_session_unread", session = %held.session, %error);
            }
        }
        crate::transport::announce(&self.home, now);
    }

    fn read(
        &self,
        session: &instrukt_core::ids::SessionRef,
        now: Timestamp,
    ) -> Result<(), SessionsError> {
        crate::agents::observe_capacity(&self.home, self.adapter.as_ref(), session, now)?;
        Ok(())
    }
}

/// The runner's watch thread.
pub(super) struct Worker {
    wake: Option<SyncSender<()>>,
    stop: Arc<dyn Fn() + Send + Sync>,
    handle: Option<JoinHandle<()>>,
}

impl Worker {
    /// Starts the thread; `None` when the runtime reports nothing.
    pub(super) fn start(
        home: &Home,
        adapter: Arc<dyn RuntimeAdapter>,
        work: Option<Arc<dyn SessionBindings>>,
        clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    ) -> std::io::Result<Option<Self>> {
        let Some(mut watch) = adapter.capacity_watch() else {
            return Ok(None);
        };
        let stopped = Arc::new(AtomicBool::new(false));
        let stop: Arc<dyn Fn() + Send + Sync> = {
            let (stopped, stopper, home) = (Arc::clone(&stopped), watch.stopper(), home.clone());
            Arc::new(move || {
                stopped.store(true, Ordering::SeqCst);
                stopper();
                crate::state::worker_state(&home, NAME, None);
            })
        };
        let on_stop = Arc::clone(&stop);
        instrukt_core::process::on_stop(Box::new(move || on_stop()))?;
        let (wake, wakes) = mpsc::sync_channel::<()>(1);
        let recorder = Recorder {
            home: home.clone(),
            adapter,
            work,
            clock,
        };
        let handle = std::thread::Builder::new()
            .name(NAME.into())
            .spawn(move || {
                loop {
                    let ended = watch.watch(&recorder.home, &mut |report| match report {
                        CapacityReport::Watching { gap } => {
                            crate::state::worker_state(&recorder.home, NAME, None);
                            tracing::debug!(event = "quota_watch_reporting", gap);
                            if gap {
                                recorder.catch_up();
                            }
                        }
                        CapacityReport::Exhausted(session, outcome) => {
                            recorder.exhausted(session, outcome);
                        }
                    });
                    if stopped.load(Ordering::SeqCst) {
                        break;
                    }
                    if let Err(error) = ended {
                        tracing::warn!(event = "quota_watch_broke_off", %error);
                        crate::state::worker_state(&recorder.home, NAME, Some(&error.to_string()));
                    }
                    if wakes.recv().is_err() {
                        break;
                    }
                }
            })?;
        Ok(Some(Self {
            wake: Some(wake),
            stop,
            handle: Some(handle),
        }))
    }

    /// Has a report that broke off start again.
    pub(super) fn wake(&self) {
        if let Some(wake) = &self.wake
            && let Err(TrySendError::Disconnected(())) = wake.try_send(())
        {
            tracing::warn!(event = "quota_watch_gone");
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        (self.stop)();
        drop(self.wake.take());
        if let Some(handle) = self.handle.take()
            && handle.join().is_err()
        {
            tracing::error!(event = "quota_watch_panicked");
        }
    }
}
