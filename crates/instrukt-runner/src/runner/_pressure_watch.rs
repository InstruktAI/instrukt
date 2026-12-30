//! The runtime's standing host-pressure report, kept by the runner on a thread
//! of its own (`host-resource-admission`, "Pressure reported by the runtime").
//! Sustained `severe` processor or memory pressure records one deduplicated
//! `instrukt.upkeep.host_pressure.stalled` transition and announces it at once;
//! recovery to `none` on both closes the episode once. A report that breaks off
//! restarts on the runner's next wake.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::thread::JoinHandle;

use instrukt_core::home::Home;
use jiff::Timestamp;

use crate::host_resources::_pressure::PressureTracker;
use crate::maintenance::AnnouncePolicy;
use crate::runtime::{PressureReport, RuntimeAdapter};
use crate::state::RunnerState;

/// The worker's name in its failure file and `instrukt events status`.
const NAME: &str = "pressure-watch";

/// The runner's standing host-pressure watch thread.
pub(super) struct Worker {
    wake: Option<SyncSender<()>>,
    stop: Arc<dyn Fn() + Send + Sync>,
    handle: Option<JoinHandle<()>>,
}

impl Worker {
    /// Starts the thread; `None` when the runtime has no standing pressure report.
    pub(super) fn start(
        home: &Home,
        adapter: Arc<dyn RuntimeAdapter>,
        clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    ) -> std::io::Result<Option<Self>> {
        let Some(mut watch) = adapter.pressure_watch() else {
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
        let home = home.clone();
        let state = RunnerState::new(&home);
        let handle = std::thread::Builder::new()
            .name(NAME.into())
            .spawn(move || {
                let mut tracker = PressureTracker::default();
                loop {
                    let ended = watch.watch(&home, &mut |report| match report {
                        PressureReport::Watching => {
                            crate::state::worker_state(&home, NAME, None);
                            tracing::debug!(event = "pressure_watch_reporting");
                        }
                        PressureReport::Reading(pressure) => {
                            let now = clock();
                            tracker.observe(pressure, now);
                            tracker.evaluate_reading(
                                &home,
                                &state,
                                now,
                                AnnouncePolicy::AnnounceNow,
                            );
                        }
                        PressureReport::Tick => {
                            let now = clock();
                            tracker.evaluate_tick(&home, &state, now, AnnouncePolicy::AnnounceNow);
                        }
                    });
                    if stopped.load(Ordering::SeqCst) {
                        break;
                    }
                    if let Err(error) = ended {
                        tracker.connection_lost(clock());
                        tracing::warn!(event = "pressure_watch_broke_off", %error);
                        crate::state::worker_state(&home, NAME, Some(&error.to_string()));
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
            tracing::warn!(event = "pressure_watch_gone");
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
            tracing::error!(event = "pressure_watch_panicked");
        }
    }
}
