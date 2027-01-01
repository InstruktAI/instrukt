//! Bounded asynchronous admission, load accounting, and drained shutdown for
//! the receiver's routes.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, watch};

/// Reason a request could not be admitted into a route's bounded task pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AdmissionRefusal {
    ShuttingDown,
    Overloaded,
}

/// Owned admission slot bound to a single spawned task.
pub(super) struct AdmissionTicket {
    permit: OwnedSemaphorePermit,
    in_flight: InFlightGuard,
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
        tokio::spawn(async move {
            let _slot = (self.permit, self.in_flight);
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
        Ok(AdmissionTicket {
            permit,
            in_flight: self.track(),
            shutdown: self.shutdown_rx.clone(),
        })
    }

    /// Runs `fut` in a task of its own as soon as a slot is free. What comes
    /// beyond the bound waits for its turn instead of being refused, and the
    /// drain waits for it too.
    pub(super) fn run_when_free<Fut>(&self, fut: Fut)
    where
        Fut: Future<Output = ()> + Send + 'static,
    {
        let in_flight = self.track();
        let permits = Arc::clone(&self.permits);
        tokio::spawn(async move {
            let _in_flight = in_flight;
            if let Ok(_permit) = permits.acquire().await {
                fut.await;
            }
        });
    }

    fn track(&self) -> InFlightGuard {
        self.in_flight.fetch_add(1, Ordering::AcqRel);
        InFlightGuard {
            in_flight: Arc::clone(&self.in_flight),
            drained: Arc::clone(&self.drained),
        }
    }

    /// Signal cancellation and drain in-flight tasks up to `self.drain_budget`.
    pub(super) async fn shutdown_and_drain(&self) {
        self.shutdown_tx.send_replace(true);
        let drained = async {
            loop {
                let notified = self.drained.notified();
                if self.in_flight.load(Ordering::Acquire) == 0 {
                    break;
                }
                notified.await;
            }
        };
        if tokio::time::timeout(self.drain_budget, drained)
            .await
            .is_err()
        {
            tracing::warn!(
                event = "webhook_admission_drain_timed_out",
                route = self.route_label,
                remaining = self.in_flight.load(Ordering::Acquire),
                "in-flight webhook requests did not finish before shutdown drain deadline"
            );
        }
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

    #[tokio::test]
    async fn refuses_overload_and_drains_on_shutdown() {
        let admission = BoundedAdmission::new("test", 1, Duration::from_secs(2));
        let observed_shutdown = Arc::new(std::sync::atomic::AtomicBool::new(false));

        let ticket = admission.admit().expect("first slot available");
        assert!(matches!(
            admission.admit(),
            Err(AdmissionRefusal::Overloaded)
        ));

        let mut shutdown = ticket.shutdown_receiver();
        let observed_clone = Arc::clone(&observed_shutdown);
        ticket.spawn(async move {
            let _ = shutdown.wait_for(|stop| *stop).await;
            observed_clone.store(true, Ordering::Release);
        });

        admission.shutdown_and_drain().await;
        assert!(observed_shutdown.load(Ordering::Acquire));
        assert!(matches!(
            admission.admit(),
            Err(AdmissionRefusal::ShuttingDown)
        ));
    }

    #[tokio::test]
    async fn work_beyond_the_bound_waits_for_a_slot_and_is_drained() {
        let admission = BoundedAdmission::new("test", 1, Duration::from_secs(60));
        let (release, released) = tokio::sync::oneshot::channel::<()>();
        let order = Arc::new(std::sync::Mutex::new(Vec::new()));
        let note = |name: &'static str| {
            let order = Arc::clone(&order);
            move || order.lock().expect("order").push(name)
        };
        let (first, second) = (note("first"), note("second"));
        admission.run_when_free(async move {
            released.await.expect("released");
            first();
        });
        admission.run_when_free(async move { second() });
        // Both tasks have run as far as they can on this one thread.
        tokio::task::yield_now().await;
        assert!(order.lock().expect("order").is_empty());

        release.send(()).expect("the first is waiting");
        admission.shutdown_and_drain().await;
        assert_eq!(*order.lock().expect("order"), ["first", "second"]);
    }
}
