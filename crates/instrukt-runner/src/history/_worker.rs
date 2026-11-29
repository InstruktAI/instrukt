//! Periodic owner maintenance, independent of native events and live dispatch.
use super::{HistoryError, Sources, maintain};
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
        let (stop, stopping) = mpsc::sync_channel(1);
        let handle = std::thread::Builder::new()
            .name("history-maintenance".into())
            .spawn(move || {
                let mut failure = None;
                loop {
                    match current.get().history_enabled() {
                        Ok(false) => break,
                        Ok(true) => match maintain(&home, &env, &sources, clock()) {
                            Ok(_) => {
                                failure = None;
                                crate::state::worker_state(&home, EXTRACTION, None);
                            }
                            Err(error) => {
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
                crate::state::worker_state(&home, EXTRACTION, None);
            })
            .map_err(|source| HistoryError::Io {
                path: "history maintenance worker".into(),
                source,
            })?;
        Ok(Self {
            stop,
            handle: Some(handle),
        })
    }
    pub(crate) fn ended(&self) -> bool {
        self.handle.as_ref().is_none_or(JoinHandle::is_finished)
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        if let Err(error) = self.stop.send(()) {
            tracing::debug!(event="history_worker_already_stopped",%error);
        }
        if let Some(handle) = self.handle.take()
            && handle.join().is_err()
        {
            tracing::error!(event = "history_worker_panicked");
        }
    }
}
