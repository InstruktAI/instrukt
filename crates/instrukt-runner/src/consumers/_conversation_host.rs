//! Host-local `company-conversations` JetStream publisher and consumer
//! supervision inside `instrukt run`.
use std::sync::Arc;

use instrukt_core::config::{Admitted, Current};
use jiff::Timestamp;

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
#[derive(Default)]
pub(crate) struct ConversationConsumerHost {
    workers: Option<KeyedWorkers>,
    transport: Option<serde_yaml_ng::Value>,
    handover_pending: bool,
}

impl ConversationConsumerHost {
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
        let started = (|| -> Result<KeyedWorkers, String> {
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
            if let Err(error) = runtime.prepare() {
                tracing::warn!(
                    event = "conversation_consumer_initial_prepare_failed",
                    %error
                );
            }
            runtime.start(Arc::clone(clock)).map_err(|e| e.to_string())
        })();
        match started {
            Ok(workers) => {
                self.workers = Some(workers);
                self.transport = transport_settings;
                crate::state::worker_state(cx.home, CONVERSATIONS_CONSUMER, None);
            }
            Err(error) => {
                tracing::error!(event = "conversation_consumer_unstarted", %error);
                crate::state::worker_state(cx.home, CONVERSATIONS_CONSUMER, Some(&error));
            }
        }
    }
}
