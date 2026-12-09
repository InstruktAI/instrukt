//! Host-local `company-conversations` JetStream publisher and consumer
//! supervision inside `instrukt run`.
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use instrukt_core::config::{Admitted, Current};
use jiff::Timestamp;

use crate::interfaces::CompanySupervision;
use crate::runner::RunnerContext;
use crate::state::RunnerState;
use crate::transport::{CONVERSATIONS_CONSUMER, EventTransport};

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

/// Supervises the host-local `company-conversations` keyed JetStream consumer
/// across `nats` transport setting changes inside `instrukt run`.
pub(crate) struct ConversationConsumerHost {
    workers: Option<KeyedWorkers>,
    transport: Option<serde_yaml_ng::Value>,
    handover_pending: bool,
    prepared: Arc<AtomicBool>,
    supervise: tokio::sync::mpsc::Sender<()>,
}

impl ConversationConsumerHost {
    pub(crate) fn new(supervise: tokio::sync::mpsc::Sender<()>) -> Self {
        Self {
            workers: None,
            transport: None,
            handover_pending: false,
            prepared: Arc::new(AtomicBool::new(false)),
            supervise,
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
