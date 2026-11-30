//! The client of the local NATS server: one connection authenticated with
//! this computer's key, the JetStream context of its local domain, a health
//! probe and idempotent stream provisioning
//! (`project/instrukt/spec/feature/runner/module-installation`, Local NATS
//! server). Streams are provisioned by the parts that use them.

use std::time::Duration;

use async_nats::jetstream::{self, context, stream};
use instrukt_core::config::NatsSettings;

/// How long reaching the local server may take before the connection fails.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, thiserror::Error)]
pub enum NatsError {
    #[error("cannot connect to the local NATS server with this computer's key: {0}")]
    Connect(#[from] async_nats::ConnectError),
    #[error("the local NATS server does not answer JetStream for this computer's key: {0}")]
    JetStream(#[from] context::AccountError),
    #[error("cannot create or update stream {name}: {source}")]
    Stream {
        name: String,
        #[source]
        source: context::CreateStreamError,
    },
}

/// A connection to the local NATS server and its JetStream context.
pub struct NatsClient {
    jetstream: jetstream::Context,
}

impl NatsClient {
    /// Connects with the key `settings` carries; the context addresses the
    /// server's local JetStream domain.
    pub async fn connect(settings: &NatsSettings) -> Result<Self, NatsError> {
        let client = async_nats::ConnectOptions::new()
            .nkey(settings.seed.clone())
            .connection_timeout(CONNECT_TIMEOUT)
            .name("instrukt")
            .connect(settings.url.as_str())
            .await?;
        Ok(Self {
            jetstream: jetstream::with_domain(client, &settings.domain),
        })
    }

    pub fn jetstream(&self) -> &jetstream::Context {
        &self.jetstream
    }

    /// Whether the server answers this key's JetStream account.
    pub async fn health(&self) -> Result<(), NatsError> {
        self.jetstream.query_account().await?;
        Ok(())
    }

    /// Creates the stream `config` names, or brings an existing one to
    /// `config`; repeating it changes nothing.
    pub async fn ensure_stream(&self, config: stream::Config) -> Result<stream::Info, NatsError> {
        let name = config.name.clone();
        self.jetstream
            .create_or_update_stream(config)
            .await
            .map_err(|source| NatsError::Stream { name, source })
    }
}
