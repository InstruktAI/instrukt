//! Periodic owner maintenance, independent of native events and live dispatch.
use super::{
    _maintenance::{Budget, EXTRACTION, supervised},
    HistoryError, Sources,
};
use instrukt_core::{
    config::{Current, Env},
    home::Home,
};
use std::{
    ops::ControlFlow,
    sync::mpsc::{self, SyncSender},
    thread::JoinHandle,
    time::Duration,
};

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
                    if step(
                        &home,
                        &env,
                        &current,
                        &sources,
                        clock(),
                        &stopped,
                        &mut failure,
                    )
                    .is_break()
                    {
                        break;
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

fn step(
    home: &Home,
    env: &Env,
    current: &Current,
    sources: &Sources,
    now: jiff::Timestamp,
    stopped: &std::sync::Arc<std::sync::atomic::AtomicBool>,
    failure: &mut Option<String>,
) -> ControlFlow<()> {
    if stopped.load(std::sync::atomic::Ordering::Acquire) {
        return ControlFlow::Break(());
    }
    match current.get().history_enabled() {
        Ok(false) => return ControlFlow::Break(()),
        Ok(true) => match supervised(
            home,
            env,
            sources,
            now,
            Budget::with_stop(std::sync::Arc::clone(stopped)),
        ) {
            Ok(outcome) => {
                if stopped.load(std::sync::atomic::Ordering::Acquire) {
                    return ControlFlow::Break(());
                }
                if outcome.clears_failure() {
                    *failure = None;
                }
            }
            Err(error) => {
                if stopped.load(std::sync::atomic::Ordering::Acquire) {
                    return ControlFlow::Break(());
                }
                let cause = error.to_string();
                if failure.as_ref() != Some(&cause) {
                    tracing::warn!(event="history_worker_failing",%error);
                    *failure = Some(cause);
                }
            }
        },
        Err(error) => {
            tracing::warn!(event="history_enablement_unreadable",%error);
        }
    }
    ControlFlow::Continue(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::_maintenance::tests::Fixture;
    use instrukt_core::config::Admitted;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    #[test]
    fn worker_step_preserves_failure_across_skipped_pass_and_clears_on_execution_or_disable() {
        let fixture = Fixture::new();
        let current = Current::new(Admitted::load(&fixture.home).unwrap().generation);
        let stopped = Arc::new(AtomicBool::new(false));
        let mut failure = None;

        let t0: jiff::Timestamp = "2026-12-01T13:00:00Z".parse().unwrap();
        assert!(
            step(
                &fixture.home,
                &fixture.env,
                &current,
                &fixture.sources,
                t0,
                &stopped,
                &mut failure
            )
            .is_continue()
        );
        assert!(failure.is_some());
        assert!(fixture.extraction_failed());

        // Backoff-skipped pass inside 60s leaves both in-memory tracker and worker failure intact.
        let t_backoff: jiff::Timestamp = "2026-12-01T13:00:05Z".parse().unwrap();
        assert!(
            step(
                &fixture.home,
                &fixture.env,
                &current,
                &fixture.sources,
                t_backoff,
                &stopped,
                &mut failure
            )
            .is_continue()
        );
        assert!(failure.is_some());
        assert!(fixture.extraction_failed());

        // Genuine execution clears both worker failure and in-memory tracker.
        fixture.fail.store(false, Ordering::Release);
        let t_due: jiff::Timestamp = "2026-12-01T13:01:05Z".parse().unwrap();
        assert!(
            step(
                &fixture.home,
                &fixture.env,
                &current,
                &fixture.sources,
                t_due,
                &stopped,
                &mut failure
            )
            .is_continue()
        );
        assert!(failure.is_none());
        assert!(!fixture.extraction_failed());

        // Disabling modules.history breaks the worker loop and allows clean worker-exit clearing.
        fixture.fail.store(true, Ordering::Release);
        let t_later: jiff::Timestamp = "2026-12-01T13:15:00Z".parse().unwrap();
        assert!(
            step(
                &fixture.home,
                &fixture.env,
                &current,
                &fixture.sources,
                t_later,
                &stopped,
                &mut failure
            )
            .is_continue()
        );
        assert!(fixture.extraction_failed());

        fixture.set_history_enabled(false);
        let disabled = Current::new(Admitted::load(&fixture.home).unwrap().generation);
        let mut worker = Worker::start(
            &fixture.home,
            &fixture.env,
            disabled,
            fixture.sources.clone(),
            Arc::new(move || t_later),
        )
        .unwrap();
        worker.handle.take().unwrap().join().unwrap();
        assert!(!fixture.extraction_failed());
    }
}
