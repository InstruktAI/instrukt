//! The clients of the two messaging endpoints: the local NATS server and the
//! cluster endpoint, each reached with this computer's key, with a health
//! probe and idempotent stream provisioning
//! (`project/instrukt/spec/feature/runner/module-installation`, Local NATS
//! server). Streams are provisioned by the parts that use them.

use std::time::Duration;

use async_nats::jetstream::{self, context, stream};
use instrukt_core::config::NatsSettings;

use super::EventScope;

/// How long reaching a server may take before the connection fails.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, thiserror::Error)]
pub enum NatsError {
    #[error("cannot connect to the {endpoint} NATS server with this computer's key: {source}")]
    Connect {
        endpoint: &'static str,
        #[source]
        source: async_nats::ConnectError,
    },
    #[error("the NATS server does not answer JetStream for this computer's key: {0}")]
    JetStream(#[from] context::AccountError),
    #[error("cannot create or update stream {name}: {source}")]
    Stream {
        name: String,
        #[source]
        source: context::CreateStreamError,
    },
}

/// A connection to one NATS server and its JetStream context.
#[derive(Clone)]
pub struct NatsClient {
    jetstream: jetstream::Context,
}

impl NatsClient {
    /// Connects to the server at `url` with the key `seed` names; `endpoint`
    /// names the server in a failure.
    async fn connect(url: &str, seed: &str, endpoint: &'static str) -> Result<Self, NatsError> {
        let client = async_nats::ConnectOptions::new()
            .nkey(seed.to_owned())
            .connection_timeout(CONNECT_TIMEOUT)
            .name("instrukt")
            .connect(url)
            .await
            .map_err(|source| NatsError::Connect { endpoint, source })?;
        Ok(Self {
            jetstream: jetstream::new(client),
        })
    }

    /// Connects to the local server alone.
    pub async fn connect_local(settings: &NatsSettings) -> Result<Self, NatsError> {
        Self::connect(&settings.local, &settings.seed, "local").await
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

/// The clients of both messaging endpoints. One connection serves both when
/// they name the same server, and when only the local endpoint is
/// configured, which is reported as the cluster fallback.
#[derive(Clone)]
pub struct NatsEndpoints {
    local: NatsClient,
    cluster: NatsClient,
}

impl NatsEndpoints {
    pub async fn connect(settings: &NatsSettings) -> Result<Self, NatsError> {
        let local = NatsClient::connect_local(settings).await?;
        let cluster = match settings.cluster.as_deref() {
            None => {
                tracing::warn!(
                    event = "cluster_nats_fallback",
                    "the cluster NATS endpoint is unconfigured; cluster events use the local server"
                );
                local.clone()
            }
            Some(url) if url == settings.local => local.clone(),
            Some(url) => NatsClient::connect(url, &settings.seed, "cluster").await?,
        };
        Ok(Self { local, cluster })
    }

    /// The client of `scope`'s endpoint.
    pub fn endpoint(&self, scope: EventScope) -> &NatsClient {
        match scope {
            EventScope::Local => &self.local,
            EventScope::Cluster => &self.cluster,
        }
    }
}
