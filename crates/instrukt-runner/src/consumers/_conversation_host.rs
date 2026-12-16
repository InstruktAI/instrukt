//! Host-local `company-conversations` JetStream publisher and consumer
//! supervision inside `instrukt run`.
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use instrukt_core::config::{Admitted, ConversationRoute, Current, NatsTransport};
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
            && let (Some(settings), Some(cluster), Some(intake_ref)) =
                (nats_settings.as_ref(), cluster_tls, intake.as_ref())
            && let Ok(computer) = instrukt_core::machine::machine_id(cx.home)
        {
            for admitted_route in admitted.conversation_routes_for_destination(&computer) {
                if !admitted_route.is_remote() {
                    continue;
                }
                let Some(pairing) = &admitted_route.pairing else {
                    continue;
                };
                let Some(dest_priv) = &pairing.destination_private_key else {
                    continue;
                };
                let conv_route = ConversationRoute {
                    route: admitted_route.route.clone(),
                    kind: admitted_route.kind.clone(),
                    ingress_computer: admitted_route.ingress_computer.clone(),
                    computer: admitted_route.computer.clone(),
                    company: admitted_route.company.clone(),
                    connector: admitted_route.connector.clone(),
                    registration: admitted_route.registration.clone(),
                    pairing: None,
                };
                let fp = RelayResponderFingerprint {
                    route: admitted_route.route.clone(),
                    kind: admitted_route.kind.clone(),
                    ingress_computer: admitted_route.ingress_computer.as_str().to_owned(),
                    destination_computer: admitted_route.computer.as_str().to_owned(),
                    company: admitted_route.company.to_string(),
                    connector: admitted_route.connector.to_string(),
                    canonical_registration: admitted_route.canonical_registration(),
                    ingress_public_key: pairing.ingress_public_key.clone(),
                    destination_public_key: pairing.destination_public_key.clone(),
                    destination_private_seed: dest_priv.as_str().to_owned(),
                    cluster_url: cluster.url().to_owned(),
                    local_url: settings.local.clone(),
                    nats_seed: settings.seed.clone(),
                };
                let target = DestinationRelayRoute {
                    route: conv_route,
                    destination_private_seed: dest_priv.as_str().to_owned(),
                    destination_public_key: pairing.destination_public_key.clone(),
                    ingress_public_key: pairing.ingress_public_key.clone(),
                };
                desired.insert(admitted_route.route.clone(), (fp, target));
            }
            let _ = intake_ref;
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
                                    ConversationIntakeError::Conflict
                                    | ConversationIntakeError::Malformed
                                    | ConversationIntakeError::Unauthorized,
                                )) => {
                                    return RelayAckStatus::Rejected {
                                        reason: "route or registration mismatch".into(),
                                    };
                                }
                                Ok(Err(ConversationIntakeError::Unavailable(reason))) => {
                                    return RelayAckStatus::Unavailable { reason };
                                }
                                Err(_) => {
                                    return RelayAckStatus::Unavailable {
                                        reason: "local validation failed".into(),
                                    };
                                }
                            }
                            let remaining = deadline.saturating_duration_since(Instant::now());
                            if remaining.is_zero() {
                                return RelayAckStatus::Unavailable {
                                    reason: "deadline expired".into(),
                                };
                            }
                            let Ok(local_client) = endpoints.local_endpoint_within(remaining).await
                            else {
                                return RelayAckStatus::Unavailable {
                                    reason: "local NATS unavailable".into(),
                                };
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
                                Err(err) => RelayAckStatus::Unavailable {
                                    reason: err.to_string(),
                                },
                            }
                        })
                    }
                });

                let mut retry_stop = stop_rx.clone();
                while !*retry_stop.borrow() {
                    match endpoints
                        .cluster_tls_endpoint_within(Duration::from_secs(5))
                        .await
                    {
                        Ok(cluster_client) => {
                            let res = serve_destination_route(
                                cluster_client,
                                target.clone(),
                                Arc::clone(&accept),
                                Arc::clone(&clock),
                                stop_rx.clone(),
                                None,
                            )
                            .await;
                            if *retry_stop.borrow() {
                                break;
                            }
                            if let Err(err) = res {
                                tracing::warn!(
                                    event = "conversation_relay_responder_stopped",
                                    route = %target.route.route,
                                    error = %err,
                                );
                            }
                        }
                        Err(err) => {
                            tracing::warn!(
                                event = "conversation_relay_cluster_connect_failed",
                                route = %target.route.route,
                                error = %err,
                            );
                        }
                    }
                    tokio::select! {
                        biased;
                        _ = retry_stop.wait_for(|s| *s) => break,
                        () = tokio::time::sleep(Duration::from_secs(2)) => {}
                    }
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
