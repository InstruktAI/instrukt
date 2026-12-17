//! Host-local `company-conversations` JetStream publisher and consumer
//! supervision inside `instrukt run`.
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use instrukt_core::config::{Admitted, AdmittedRouteDelivery, Current, NatsTransport};
use jiff::Timestamp;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::interfaces::{CompanySupervision, ConversationIntake, ConversationIntakeError};
use crate::runner::RunnerContext;
use crate::state::RunnerState;
use crate::transport::conversation_relay::{
    DestinationRelayRoute, LocalAcceptFn, RelayAckStatus, publish_local_conversation_within,
    serve_destination_route,
};
use crate::transport::{CONVERSATIONS_CONSUMER, EventTransport, NatsEndpoints};

use super::{KeyedConsumerConfig, KeyedConsumerRuntime, KeyedWorkers};

struct CachedConversationTransport {
    local: String,
    seed: String,
    transport: Arc<EventTransport>,
}

/// Live NATS JetStream publisher for inbound company conversation messages.
/// Follows `Current` transport updates without holding its cache mutex across
/// network I/O.
pub(crate) struct LiveConversationPublisher {
    current: Current,
    cached: std::sync::Mutex<Option<CachedConversationTransport>>,
}

impl LiveConversationPublisher {
    pub(crate) fn new(current: Current) -> Self {
        Self {
            current,
            cached: std::sync::Mutex::new(None),
        }
    }

    fn transport(&self) -> Result<Arc<EventTransport>, String> {
        let admitted = self.current.get();
        let settings = admitted
            .global()
            .nats()
            .map_err(|error| format!("local NATS settings unavailable: {error}"))?;
        let mut slot = self
            .cached
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(cached) = slot.as_ref()
            && cached.local == settings.local
            && cached.seed == settings.seed
        {
            return Ok(Arc::clone(&cached.transport));
        }
        let transport = Arc::new(
            EventTransport::from_config(admitted.global())
                .map_err(|error| format!("local NATS transport unavailable: {error}"))?,
        );
        *slot = Some(CachedConversationTransport {
            local: settings.local,
            seed: settings.seed,
            transport: Arc::clone(&transport),
        });
        Ok(transport)
    }
}

impl crate::interfaces::ConversationPublisher for LiveConversationPublisher {
    fn publish(&self, msg_id: &str, payload: Vec<u8>) -> Result<(), String> {
        self.transport()?
            .publish_conversation(msg_id, payload)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

#[derive(Clone, PartialEq, Eq)]
struct RelayResponderFingerprint {
    route: String,
    kind: String,
    ingress_computer: String,
    destination_computer: String,
    company: String,
    connector: String,
    canonical_registration: String,
    ingress_public_key: String,
    destination_public_key: String,
    destination_private_seed: String,
    cluster_url: String,
    local_url: String,
    nats_seed: String,
}

struct HostedRelayResponder {
    fingerprint: RelayResponderFingerprint,
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}

/// Supervises the host-local `company-conversations` keyed JetStream consumer
/// and exact-subject cross-computer conversation relay responders across
/// `nats` and `ingress.conversations` setting changes inside `instrukt run`.
pub(crate) struct ConversationConsumerHost {
    workers: Option<KeyedWorkers>,
    transport: Option<serde_yaml_ng::Value>,
    handover_pending: bool,
    prepared: Arc<AtomicBool>,
    supervise: tokio::sync::mpsc::Sender<()>,
    relay_responders: BTreeMap<String, HostedRelayResponder>,
}

impl Drop for ConversationConsumerHost {
    fn drop(&mut self) {
        for responder in self.relay_responders.values() {
            responder.stop.send_replace(true);
        }
        self.relay_responders.clear();
    }
}

impl ConversationConsumerHost {
    pub(crate) fn new(supervise: tokio::sync::mpsc::Sender<()>) -> Self {
        Self {
            workers: None,
            transport: None,
            handover_pending: false,
            prepared: Arc::new(AtomicBool::new(false)),
            supervise,
            relay_responders: BTreeMap::new(),
        }
    }

    /// Whether company connectors may be reconciled for `admitted`: either
    /// local NATS is not declared (so `connections.check()` only stops any
    /// previously hosted connectors) or `INSTRUKT_CONVERSATIONS` and its
    /// durable `company-conversations-*` consumer are already prepared on the
    /// active local NATS endpoint.
    pub(crate) fn ready_for_connectors(&self, admitted: &Admitted) -> bool {
        let nats_declared = admitted
            .global()
            .nats_declaration()
            .ok()
            .flatten()
            .is_some();
        !nats_declared
            || (self.workers.is_some()
                && !self.handover_pending
                && self.prepared.load(Ordering::Acquire))
    }

    pub(crate) fn check_connectors(
        &self,
        admitted: &Admitted,
        connections: Option<&mut Box<dyn CompanySupervision>>,
    ) {
        if self.ready_for_connectors(admitted)
            && let Some(connections) = connections
        {
            connections.check();
        }
    }

    pub(crate) fn reconcile(
        &mut self,
        cx: &RunnerContext<'_>,
        state: &RunnerState,
        current: &Current,
        admitted: &Admitted,
        clock: &Arc<dyn Fn() -> Timestamp + Send + Sync>,
    ) {
        let Some(company) = cx.wiring.company.as_deref() else {
            return;
        };
        let transport_settings = admitted
            .global()
            .get(Some(instrukt_core::config::NATS_KEY), cx.env)
            .ok();
        let nats_declared = admitted
            .global()
            .nats_declaration()
            .ok()
            .flatten()
            .is_some();
        if self.workers.is_some()
            && (self.handover_pending || !nats_declared || self.transport != transport_settings)
        {
            self.handover_pending = true;
            self.prepared = Arc::new(AtomicBool::new(false));
            if self
                .workers
                .as_ref()
                .is_none_or(KeyedWorkers::stop_for_handover)
            {
                tracing::info!(
                    event = "conversation_consumer_replaced",
                    cause = if nats_declared {
                        "transport settings changed"
                    } else {
                        "local nats withdrawn"
                    }
                );
                self.workers = None;
                self.transport = None;
                self.handover_pending = false;
                crate::state::worker_state(cx.home, CONVERSATIONS_CONSUMER, None);
            } else {
                crate::state::worker_state(
                    cx.home,
                    CONVERSATIONS_CONSUMER,
                    Some("waiting for previous company-conversations consumer to stop"),
                );
                return;
            }
        }
        if self.workers.is_some() || self.handover_pending || !nats_declared {
            self.reconcile_relay_responders(cx, current, admitted, clock);
            return;
        }
        let prepared = Arc::new(AtomicBool::new(false));
        let started = (|| -> Result<(KeyedWorkers, Option<String>), String> {
            let transport = Arc::new(
                EventTransport::from_config(admitted.global()).map_err(|e| e.to_string())?,
            );
            let computer =
                instrukt_core::machine::machine_id(cx.home).map_err(|e| e.to_string())?;
            let handler = company
                .conversation_handler(crate::interfaces::ConversationConsumerContext {
                    home: cx.home.clone(),
                    current: current.clone(),
                    env: cx.env.clone(),
                    runtimes: cx.wiring.runtimes.clone(),
                    clock: Arc::clone(clock),
                    session_attribution: cx.wiring.session_attribution.clone(),
                })
                .map_err(|e| e.to_string())?;
            let mut consumer_config = KeyedConsumerConfig::conversations();
            consumer_config.controlled_clock = cx
                .env
                .get("INSTRUKT_NOW")
                .is_some_and(|value| value.starts_with('@'));
            let runtime = KeyedConsumerRuntime::new(
                state.clone(),
                transport,
                computer.as_str(),
                consumer_config,
                handler,
            )
            .map_err(|e| e.to_string())?;
            let prepare_failure = match runtime.prepare() {
                Ok(_) => {
                    prepared.store(true, Ordering::Release);
                    None
                }
                Err(error) => {
                    tracing::warn!(
                        event = "conversation_consumer_initial_prepare_failed",
                        %error
                    );
                    Some(error.to_string())
                }
            };
            let on_prepared_flag = Arc::clone(&prepared);
            let on_prepared_home = cx.home.clone();
            let on_prepared_wake = self.supervise.clone();
            let on_prepared: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
                if !on_prepared_flag.swap(true, Ordering::AcqRel) {
                    crate::state::worker_state(&on_prepared_home, CONVERSATIONS_CONSUMER, None);
                    let _ = on_prepared_wake.try_send(());
                }
            });
            let workers = runtime
                .start_with_on_prepared(Arc::clone(clock), Some(on_prepared))
                .map_err(|e| e.to_string())?;
            Ok((workers, prepare_failure))
        })();
        match started {
            Ok((workers, prepare_failure)) => {
                self.workers = Some(workers);
                self.transport = transport_settings;
                self.prepared = prepared;
                crate::state::worker_state(
                    cx.home,
                    CONVERSATIONS_CONSUMER,
                    prepare_failure.as_deref(),
                );
            }
            Err(error) => {
                tracing::error!(event = "conversation_consumer_unstarted", %error);
                crate::state::worker_state(cx.home, CONVERSATIONS_CONSUMER, Some(&error));
            }
        }
        self.reconcile_relay_responders(cx, current, admitted, clock);
    }

    /// Supervise exact-subject cross-computer conversation relay responders on
    /// startup, reload, route removal, key rotation, and cluster changes.
    fn reconcile_relay_responders(
        &mut self,
        cx: &RunnerContext<'_>,
        current: &Current,
        admitted: &Admitted,
        clock: &Arc<dyn Fn() -> Timestamp + Send + Sync>,
    ) {
        let mut desired: BTreeMap<String, (RelayResponderFingerprint, DestinationRelayRoute)> =
            BTreeMap::new();
        let nats_settings = admitted.global().nats().ok();
        let cluster_tls = nats_settings
            .as_ref()
            .and_then(|s| s.cluster.as_ref())
            .filter(|c| c.transport() == NatsTransport::TlsFirst);
        let intake: Option<Arc<dyn ConversationIntake>> = cx
            .wiring
            .company
            .as_deref()
            .and_then(|c| c.conversation_intake(cx.env, Arc::clone(clock)));

        if self.ready_for_connectors(admitted)
            && let (Some(settings), Some(cluster), Some(_)) =
                (nats_settings.as_ref(), cluster_tls, intake.as_ref())
            && let Ok(computer) = instrukt_core::machine::machine_id(cx.home)
        {
            for admitted_route in admitted.conversation_routes_for_destination(&computer) {
                let AdmittedRouteDelivery::Remote { pairing, .. } = &admitted_route.delivery else {
                    continue;
                };
                let Some(dest_priv) = &pairing.destination_private_key else {
                    continue;
                };
                let identity = admitted_route.identity();
                let fp = RelayResponderFingerprint {
                    route: identity.route.clone(),
                    kind: identity.kind.clone(),
                    ingress_computer: identity.ingress_computer.as_str().to_owned(),
                    destination_computer: identity.destination_computer.as_str().to_owned(),
                    company: identity.company.to_string(),
                    connector: identity.connector.to_string(),
                    canonical_registration: identity.canonical_registration(),
                    ingress_public_key: pairing.ingress_public_key.clone(),
                    destination_public_key: pairing.destination_public_key.clone(),
                    destination_private_seed: dest_priv.as_str().to_owned(),
                    cluster_url: cluster.url().to_owned(),
                    local_url: settings.local.clone(),
                    nats_seed: settings.seed.clone(),
                };
                let target = DestinationRelayRoute {
                    target: identity,
                    destination_private_seed: dest_priv.as_str().to_owned(),
                    destination_public_key: pairing.destination_public_key.clone(),
                    ingress_public_key: pairing.ingress_public_key.clone(),
                };
                desired.insert(admitted_route.route.clone(), (fp, target));
            }
        }

        // Stop stale, removed, rotated, or finished responders first.
        let stale: Vec<String> = self
            .relay_responders
            .iter()
            .filter_map(|(route_name, hosted)| {
                let keep = !hosted.task.is_finished()
                    && desired
                        .get(route_name)
                        .is_some_and(|(fp, _)| *fp == hosted.fingerprint);
                (!keep).then(|| route_name.clone())
            })
            .collect();
        for route_name in stale {
            if let Some(hosted) = self.relay_responders.remove(&route_name) {
                hosted.stop.send_replace(true);
            }
        }

        let (Some(settings), Some(intake)) = (nats_settings, intake) else {
            return;
        };
        let Ok(rt) = instrukt_outside::runtime::runtime() else {
            return;
        };

        for (route_name, (fp, target)) in desired {
            if self.relay_responders.contains_key(&route_name) {
                continue;
            }
            let (stop_tx, stop_rx) = watch::channel(false);
            let endpoints = Arc::new(NatsEndpoints::new(settings.clone()));
            let home = cx.home.clone();
            let current = current.clone();
            let intake = Arc::clone(&intake);
            let clock = Arc::clone(clock);
            let wake = self.supervise.clone();

            let task = rt.spawn(async move {
                let accept: LocalAcceptFn = Arc::new({
                    let home = home.clone();
                    let current = current.clone();
                    let intake = Arc::clone(&intake);
                    let endpoints = Arc::clone(&endpoints);
                    move |route, submission, deadline| {
                        let home = home.clone();
                        let current = current.clone();
                        let intake = Arc::clone(&intake);
                        let endpoints = Arc::clone(&endpoints);
                        Box::pin(async move {
                            let live = current.get();
                            let valid = tokio::task::spawn_blocking({
                                let home = home.clone();
                                let intake = Arc::clone(&intake);
                                let route = route.clone();
                                let msg_id = submission.msg_id.clone();
                                let payload = submission.payload.clone();
                                move || {
                                    intake.validate_local_acceptance(
                                        &home,
                                        Some(&live),
                                        &route,
                                        &msg_id,
                                        &payload,
                                    )
                                }
                            })
                            .await;
                            match valid {
                                Ok(Ok(())) => {}
                                Ok(Err(
                                    ConversationIntakeError::Conflict(reason)
                                    | ConversationIntakeError::Malformed(reason)
                                    | ConversationIntakeError::Unauthorized(reason),
                                )) => {
                                    tracing::warn!(
                                        event = "conversation_relay_local_acceptance_rejected",
                                        route = %route.route,
                                        reason = %reason,
                                    );
                                    return RelayAckStatus::Rejected {
                                        reason: "route or registration mismatch".into(),
                                    };
                                }
                                Ok(Err(ConversationIntakeError::Unavailable(reason))) => {
                                    tracing::warn!(
                                        event = "conversation_relay_local_acceptance_unavailable",
                                        route = %route.route,
                                        reason = %reason,
                                    );
                                    return RelayAckStatus::Unavailable { reason };
                                }
                                Err(error) => {
                                    tracing::warn!(
                                        event = "conversation_relay_local_validate_task_failed",
                                        route = %route.route,
                                        %error,
                                    );
                                    return RelayAckStatus::Unavailable {
                                        reason: "local validation failed".into(),
                                    };
                                }
                            }
                            let remaining = deadline.saturating_duration_since(Instant::now());
                            if remaining.is_zero() {
                                tracing::warn!(
                                    event = "conversation_relay_local_deadline_expired",
                                    route = %route.route,
                                );
                                return RelayAckStatus::Unavailable {
                                    reason: "deadline expired".into(),
                                };
                            }
                            let local_client =
                                match endpoints.local_endpoint_within(remaining).await {
                                    Ok(client) => client,
                                    Err(error) => {
                                        tracing::warn!(
                                            event = "conversation_relay_local_nats_connect_failed",
                                            route = %route.route,
                                            %error,
                                        );
                                        return RelayAckStatus::Unavailable {
                                            reason: "local NATS unavailable".into(),
                                        };
                                    }
                                };
                            match publish_local_conversation_within(
                                &local_client,
                                &submission.msg_id,
                                submission.payload,
                                deadline,
                            )
                            .await
                            {
                                Ok(_) => RelayAckStatus::Accepted,
                                Err(err) => {
                                    tracing::warn!(
                                        event = "conversation_relay_local_publish_failed",
                                        route = %route.route,
                                        error = %err,
                                    );
                                    RelayAckStatus::Unavailable {
                                        reason: err.to_string(),
                                    }
                                }
                            }
                        })
                    }
                });

                let worker_name = format!("conversation-relay:{}", target.target.route);
                let record_worker_state =
                    |home: instrukt_core::home::Home,
                     worker: String,
                     route: String,
                     error: Option<String>| async move {
                        match tokio::task::spawn_blocking(move || {
                            crate::state::worker_state(&home, &worker, error.as_deref())
                        })
                        .await
                        {
                            Ok(recorded) => recorded,
                            Err(join_err) => {
                                tracing::warn!(
                                    event = "conversation_relay_worker_state_task_failed",
                                    %route,
                                    error = %join_err,
                                );
                                false
                            }
                        }
                    };
                let mut retry_stop = stop_rx.clone();
                let mut delay = Duration::from_secs(1);
                let mut failing: Option<String> = None;
                let mut shown_healthy = false;
                while !*retry_stop.borrow() {
                    let failure_cause = match endpoints
                        .cluster_tls_endpoint_within(Duration::from_secs(5))
                        .await
                    {
                        Ok(cluster_client) => {
                            let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
                            let serve_fut = serve_destination_route(
                                cluster_client,
                                target.clone(),
                                Arc::clone(&accept),
                                Arc::clone(&clock),
                                stop_rx.clone(),
                                Some(ready_tx),
                            );
                            let ready_home = home.clone();
                            let ready_worker = worker_name.clone();
                            let ready_route = target.target.route.clone();
                            let (res, was_ready) = tokio::join!(serve_fut, async {
                                if ready_rx.await.is_ok() {
                                    if let Some(cause) = failing.take() {
                                        tracing::info!(
                                            event = "conversation_relay_responder_recovered",
                                            route = %ready_route,
                                            cause = %cause,
                                        );
                                    }
                                    if !shown_healthy {
                                        shown_healthy = record_worker_state(
                                            ready_home,
                                            ready_worker,
                                            ready_route,
                                            None,
                                        )
                                        .await;
                                    }
                                    true
                                } else {
                                    false
                                }
                            });
                            if was_ready {
                                delay = Duration::from_secs(1);
                            }
                            if *retry_stop.borrow() {
                                break;
                            }
                            match res {
                                Ok(()) => None,
                                Err(err) => Some(err.to_string()),
                            }
                        }
                        Err(err) => Some(format!("cluster connect failed: {err}")),
                    };
                    if let Some(cause) = failure_cause {
                        shown_healthy = false;
                        if failing.as_deref() != Some(cause.as_str()) {
                            tracing::warn!(
                                event = "conversation_relay_responder_failing",
                                route = %target.target.route,
                                error = %cause,
                            );
                            if record_worker_state(
                                home.clone(),
                                worker_name.clone(),
                                target.target.route.clone(),
                                Some(cause.clone()),
                            )
                            .await
                            {
                                failing = Some(cause);
                            }
                        }
                    }
                    tokio::select! {
                        biased;
                        _ = retry_stop.wait_for(|s| *s) => break,
                        () = tokio::time::sleep(delay) => {}
                    }
                    delay = (delay * 2).min(Duration::from_secs(60));
                }
                if !record_worker_state(
                    home.clone(),
                    worker_name,
                    target.target.route.clone(),
                    None,
                )
                .await
                {
                    tracing::warn!(
                        event = "conversation_relay_worker_state_clear_failed",
                        route = %target.target.route,
                    );
                }
                let _ = wake.try_send(());
            });

            self.relay_responders.insert(
                route_name,
                HostedRelayResponder {
                    fingerprint: fp,
                    stop: stop_tx,
                    task,
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use instrukt_core::config::{Admitted, GLOBAL_SCHEMA_VERSION};
    use instrukt_core::home::Home;

    use super::*;

    struct CountingSupervision(Arc<AtomicUsize>);

    impl CompanySupervision for CountingSupervision {
        fn check(&mut self) {
            self.0.fetch_add(1, Ordering::AcqRel);
        }
    }

    fn admitted_with_global_yaml(extra: &str) -> (tempfile::TempDir, Admitted) {
        crate::history::install_test_runtime();
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.root()).unwrap();
        std::fs::write(
            home.global_config(),
            format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\n{extra}"),
        )
        .unwrap();
        let candidate = Admitted::load(&home).unwrap();
        (dir, candidate.generation)
    }

    #[test]
    fn check_connectors_withholds_supervision_while_declared_local_nats_is_unprepared() {
        let (_dir, admitted) =
            admitted_with_global_yaml("nats:\n  local: {url: 'nats://127.0.0.1:4222'}\n");
        let (supervise, _rx) = tokio::sync::mpsc::channel(4);
        let host = ConversationConsumerHost::new(supervise);
        let checks = Arc::new(AtomicUsize::new(0));
        let mut supervision: Box<dyn CompanySupervision> =
            Box::new(CountingSupervision(Arc::clone(&checks)));

        assert!(!host.ready_for_connectors(&admitted));
        host.check_connectors(&admitted, Some(&mut supervision));
        assert_eq!(checks.load(Ordering::Acquire), 0);
    }

    #[test]
    fn check_connectors_runs_supervision_when_local_nats_is_not_declared() {
        let (_dir, admitted) = admitted_with_global_yaml("");
        let (supervise, _rx) = tokio::sync::mpsc::channel(4);
        let host = ConversationConsumerHost::new(supervise);
        let checks = Arc::new(AtomicUsize::new(0));
        let mut supervision: Box<dyn CompanySupervision> =
            Box::new(CountingSupervision(Arc::clone(&checks)));

        assert!(host.ready_for_connectors(&admitted));
        host.check_connectors(&admitted, Some(&mut supervision));
        assert_eq!(checks.load(Ordering::Acquire), 1);
    }
}
