//! Periodic owner maintenance, independent of native events and live dispatch.
use super::{
    _maintenance::{Budget, supervised},
    HistoryError, Sources,
};
use instrukt_core::{
    config::{Current, Env},
    home::Home,
};
use std::{
    sync::mpsc::{self, SyncSender},
    thread::JoinHandle,
    time::Duration,
};

const EXTRACTION: &str = "history-extraction";
const INTERVAL: Duration = Duration::from_secs(60);

pub(crate) struct Worker {
    stop: SyncSender<()>,
    handle: Option<JoinHandle<()>>,
    cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
}
impl Worker {
    pub(super) fn start(
        home: &Home,
        env: &Env,
        current: Current,
        sources: Sources,
        clock: std::sync::Arc<dyn Fn() -> jiff::Timestamp + Send + Sync>,
    ) -> Result<Self, HistoryError> {
        let home = home.clone();
        let env = env.clone();
        let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped = std::sync::Arc::clone(&cancelled);
        let (stop, stopping) = mpsc::sync_channel(1);
        let handle = std::thread::Builder::new()
            .name("history-maintenance".into())
            .spawn(move || {
                let mut failure = None;
                loop {
                    if stopped.load(std::sync::atomic::Ordering::Acquire) {
                        break;
                    }
                    match current.get().history_enabled() {
                        Ok(false) => break,
                        Ok(true) => match supervised(
                            &home,
                            &env,
                            &sources,
                            clock(),
                            Budget::with_stop(std::sync::Arc::clone(&stopped)),
                        ) {
                            Ok(_) => {
                                if stopped.load(std::sync::atomic::Ordering::Acquire) {
                                    break;
                                }
                                failure = None;
                                crate::state::worker_state(&home, EXTRACTION, None);
                            }
                            Err(error) => {
                                if stopped.load(std::sync::atomic::Ordering::Acquire) {
                                    break;
                                }
                                let cause = error.to_string();
                                if failure.as_ref() != Some(&cause) {
                                    tracing::warn!(event="history_worker_failing",%error);
                                    if crate::state::worker_state(&home, EXTRACTION, Some(&cause)) {
                                        failure = Some(cause);
                                    }
                                }
                            }
                        },
                        Err(error) => {
                            tracing::warn!(event="history_enablement_unreadable",%error);
                        }
                    }
                    if stopping.recv_timeout(INTERVAL).is_ok() {
                        break;
                    }
                }
                if !stopped.load(std::sync::atomic::Ordering::Acquire) {
                    crate::state::worker_state(&home, EXTRACTION, None);
                }
            })
            .map_err(|source| HistoryError::Io {
                path: "history maintenance worker".into(),
                source,
            })?;
        Ok(Self {
            stop,
            handle: Some(handle),
            cancelled,
        })
    }
    pub(crate) fn ended(&self) -> bool {
        self.handle.as_ref().is_none_or(JoinHandle::is_finished)
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.cancelled
            .store(true, std::sync::atomic::Ordering::Release);
        if let Err(error) = self.stop.send(()) {
            tracing::debug!(event="history_worker_already_stopped",%error);
        }
        // An in-flight read/atomic migration settles independently. It cannot
        // publish another batch or overwrite a successor's health after stop.
        if let Some(handle) = self.handle.take()
            && handle.is_finished()
            && handle.join().is_err()
        {
            tracing::error!(event = "history_worker_panicked");
        }
    }
}
