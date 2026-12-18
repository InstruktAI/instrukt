//! Bounded asynchronous admission, load accounting, and drained shutdown for
//! receiver routes dispatched off `webhooks.rs`'s serial accept loop.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::runtime::Runtime;
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, watch};

/// Reason a request could not be admitted into a route's bounded task pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AdmissionRefusal {
    ShuttingDown,
    Overloaded,
    RuntimeUnavailable,
}

/// Owned admission slot bound to a single spawned task.
pub(super) struct AdmissionTicket {
    permit: OwnedSemaphorePermit,
    rt: &'static Runtime,
    in_flight: Arc<AtomicUsize>,
    drained: Arc<Notify>,
    shutdown: watch::Receiver<bool>,
}

impl AdmissionTicket {
    pub(super) fn shutdown_receiver(&self) -> watch::Receiver<bool> {
        self.shutdown.clone()
    }

    pub(super) fn spawn<Fut>(self, fut: Fut)
    where
        Fut: Future<Output = ()> + Send + 'static,
    {
        let Self {
            permit,
            rt,
            in_flight,
            drained,
            ..
        } = self;
        in_flight.fetch_add(1, Ordering::AcqRel);
        rt.spawn(async move {
            let _permit = permit;
            let _guard = InFlightGuard { in_flight, drained };
            fut.await;
        });
    }
}

/// Bounded permit pool, cancellation signal, and in-flight drain tracker shared
/// by async webhook routes with independent concurrency and drain budgets.
pub(super) struct BoundedAdmission {
    route_label: &'static str,
    permits: Arc<Semaphore>,
    in_flight: Arc<AtomicUsize>,
    drained: Arc<Notify>,
    shutdown_tx: watch::Sender<bool>,
    shutdown_rx: watch::Receiver<bool>,
    drain_budget: Duration,
}

impl BoundedAdmission {
    pub(super) fn new(
        route_label: &'static str,
        max_concurrent: usize,
        drain_budget: Duration,
    ) -> Self {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        Self {
            route_label,
            permits: Arc::new(Semaphore::new(max_concurrent)),
            in_flight: Arc::new(AtomicUsize::new(0)),
            drained: Arc::new(Notify::new()),
            shutdown_tx,
            shutdown_rx,
            drain_budget,
        }
    }

    pub(super) fn admit(&self) -> Result<AdmissionTicket, AdmissionRefusal> {
        if *self.shutdown_rx.borrow() {
            return Err(AdmissionRefusal::ShuttingDown);
        }
        let Ok(permit) = Arc::clone(&self.permits).try_acquire_owned() else {
            return Err(AdmissionRefusal::Overloaded);
        };
        let rt = match instrukt_outside::runtime::runtime() {
            Ok(rt) => rt,
            Err(error) => {
                drop(permit);
                tracing::warn!(
                    event = "webhook_admission_runtime_unavailable",
                    route = self.route_label,
                    %error,
                );
                return Err(AdmissionRefusal::RuntimeUnavailable);
            }
        };
        Ok(AdmissionTicket {
            permit,
            rt,
            in_flight: Arc::clone(&self.in_flight),
            drained: Arc::clone(&self.drained),
            shutdown: self.shutdown_rx.clone(),
        })
    }

    /// Signal cancellation and drain in-flight tasks up to `self.drain_budget`.
    pub(super) fn shutdown_and_drain(&self) {
        self.shutdown_tx.send_replace(true);
        if self.in_flight.load(Ordering::Acquire) == 0 {
            return;
        }
        let Ok(rt) = instrukt_outside::runtime::runtime() else {
            tracing::warn!(
                event = "webhook_admission_drain_skipped",
                route = self.route_label,
                remaining = self.in_flight.load(Ordering::Acquire),
                "async runtime unavailable while draining in-flight webhook requests"
            );
            return;
        };
        let in_flight = Arc::clone(&self.in_flight);
        let drained = Arc::clone(&self.drained);
        let grace = self.drain_budget;
        let route_label = self.route_label;
        rt.block_on(async move {
            let wait_in_flight = Arc::clone(&in_flight);
            if tokio::time::timeout(grace, async move {
                loop {
                    let notified = drained.notified();
                    if wait_in_flight.load(Ordering::Acquire) == 0 {
                        break;
                    }
                    notified.await;
                }
            })
            .await
            .is_err()
            {
                tracing::warn!(
                    event = "webhook_admission_drain_timed_out",
                    route = route_label,
                    remaining = in_flight.load(Ordering::Acquire),
                    "in-flight webhook requests did not finish before shutdown drain deadline"
                );
            }
        });
    }
}

struct InFlightGuard {
    in_flight: Arc<AtomicUsize>,
    drained: Arc<Notify>,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if self.in_flight.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.drained.notify_waiters();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_overload_and_drains_on_shutdown() {
        let admission = BoundedAdmission::new("test", 1, Duration::from_secs(2));
        let started = Arc::new(Notify::new());
        let observed_shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));

        let ticket = admission.admit().expect("first slot available");
        assert!(matches!(
            admission.admit(),
            Err(AdmissionRefusal::Overloaded)
        ));

        let mut shutdown = ticket.shutdown_receiver();
        let started_clone = Arc::clone(&started);
        let observed_clone = Arc::clone(&observed_shutdown);
        ticket.spawn(async move {
            started_clone.notify_one();
            let _ = shutdown.wait_for(|stop| *stop).await;
            observed_clone.store(true, Ordering::Release);
        });

        let rt = instrukt_outside::runtime::runtime().expect("shared runtime");
        rt.block_on(started.notified());

        admission.shutdown_and_drain();
        assert!(observed_shutdown.load(Ordering::Acquire));
        assert!(matches!(
            admission.admit(),
            Err(AdmissionRefusal::ShuttingDown)
        ));
    }
}
