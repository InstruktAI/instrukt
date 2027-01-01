//! The clients of the two messaging endpoints: the local NATS server and the
//! cluster endpoint, each reached with this computer's key
//! (`project/instrukt/spec/feature/runner/module-installation`, Local NATS
//! server). The runner is synchronous and `async-nats` is not: this facade
//! is the one bridge between them, and the one place a NATS failure becomes
//! a [`NatsError`]. Streams, consumers and buckets are provisioned by the
//! parts that use them.

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use async_nats::jetstream::{
    self, AckKind, ErrorCode, consumer, context, kv, message::StreamMessage, publish::PublishAck,
    stream,
};
use async_nats::{HeaderMap, header::NATS_MESSAGE_ID};
use futures_util::StreamExt;
use instrukt_core::config::{NatsSettings, NatsTransport};

use super::EventScope;

/// How long reaching a server may take before the connection fails.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, thiserror::Error)]
pub enum NatsError {
    /// The endpoint could not be reached.
    #[error("cannot connect to the {} NATS server with this computer's key: {source}", .endpoint.as_str())]
    Connect {
        endpoint: EventScope,
        #[source]
        source: async_nats::ConnectError,
    },
    /// The server answered the operation with a JetStream error.
    #[error("{what}: the NATS server refused it: {description}")]
    Refused {
        what: &'static str,
        code: u64,
        description: String,
    },
    /// The operation failed otherwise: it timed out, its connection was
    /// lost, or its answer could not be read.
    #[error("{what}: {detail}")]
    Failed { what: &'static str, detail: String },
}

impl NatsError {
    /// The JetStream error code the server refused the operation with.
    pub fn refusal(&self) -> Option<ErrorCode> {
        match self {
            Self::Refused { code, .. } => Some(ErrorCode(*code)),
            _ => None,
        }
    }

    /// Whether the endpoint could not be reached at all.
    pub fn is_unreachable(&self) -> bool {
        matches!(self, Self::Connect { .. })
    }

    /// `error` from `what`: a refusal when the server answered with a
    /// JetStream error anywhere among its causes, else a failure.
    pub fn of(what: &'static str, error: &(dyn std::error::Error + 'static)) -> Self {
        let refused = std::iter::successors(Some(error), |cause| cause.source())
            .find_map(|cause| cause.downcast_ref::<jetstream::Error>());
        match refused {
            Some(refused) => Self::Refused {
                what,
                code: refused.error_code().0,
                description: refused.to_string(),
            },
            None => Self::Failed {
                what,
                detail: error.to_string(),
            },
        }
    }

    fn failed(what: &'static str, error: &dyn std::fmt::Display) -> Self {
        Self::Failed {
            what,
            detail: error.to_string(),
        }
    }
}

/// What a failure's kind says the server answered, for the kinds that carry
/// a JetStream answer of their own rather than as a cause.
trait Answer {
    fn code(&self) -> Option<ErrorCode>;
}

macro_rules! answered_inline {
    ($($kind:ty),+ $(,)?) => {$(
        impl Answer for $kind {
            fn code(&self) -> Option<ErrorCode> {
                match self {
                    Self::JetStream(answer) => Some(answer.error_code()),
                    _ => None,
                }
            }
        }
    )+};
}

answered_inline!(
    context::GetStreamErrorKind,
    context::CreateStreamErrorKind,
    stream::DeleteMessageErrorKind,
    stream::ConsumerErrorKind,
);

impl Answer for context::ConsumerInfoErrorKind {
    fn code(&self) -> Option<ErrorCode> {
        match self {
            Self::JetStream(answer) => Some(answer.error_code()),
            Self::NotFound => Some(ErrorCode::CONSUMER_NOT_FOUND),
            Self::StreamNotFound => Some(ErrorCode::STREAM_NOT_FOUND),
            _ => None,
        }
    }
}

impl Answer for stream::LastRawMessageErrorKind {
    fn code(&self) -> Option<ErrorCode> {
        match self {
            Self::JetStream(answer) => Some(answer.error_code()),
            Self::NoMessageFound => Some(ErrorCode::NO_MESSAGE_FOUND),
            _ => None,
        }
    }
}

impl Answer for context::PublishErrorKind {
    fn code(&self) -> Option<ErrorCode> {
        match self {
            Self::WrongLastSequence => Some(ErrorCode::STREAM_WRONG_LAST_SEQUENCE),
            Self::WrongLastMessageId => Some(ErrorCode::STREAM_WRONG_LAST_MESSAGE_ID),
            Self::StreamNotFound => Some(ErrorCode::STREAM_NOT_FOUND),
            _ => None,
        }
    }
}

impl NatsError {
    /// `error` from `what`, its kind's answer first, then its causes'.
    fn answered<K>(what: &'static str, error: async_nats::error::Error<K>) -> Self
    where
        K: Answer + Clone + std::fmt::Debug + std::fmt::Display + PartialEq + 'static,
    {
        Self::answered_by(what, &error)
    }

    /// [`Self::answered`] for a failure held by reference, as one found
    /// among another's causes.
    fn answered_by<K>(what: &'static str, error: &async_nats::error::Error<K>) -> Self
    where
        K: Answer + Clone + std::fmt::Debug + std::fmt::Display + PartialEq + 'static,
    {
        match error.kind().code() {
            Some(code) => Self::Refused {
                what,
                code: code.0,
                description: error.to_string(),
            },
            None => Self::of(what, error),
        }
    }
}

/// Runs `operation`, named `what` in a failure, to completion from
/// synchronous code: the one bridge from the synchronous runner to
/// `async-nats`.
pub fn wait<T: Send>(
    what: &'static str,
    operation: impl Future<Output = Result<T, NatsError>> + Send,
) -> Result<T, NatsError> {
    instrukt_outside::runtime::block_on(operation)
        .map_err(|error| NatsError::failed(what, &error))?
}

/// Headers naming `id` as the message's identity, so the stream drops a
/// repeat of it within its duplicate window.
pub fn message_id(id: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(NATS_MESSAGE_ID, id);
    headers
}

/// Settles `message` with `kind`; a positive acknowledgement waits for the
/// server to confirm it.
pub fn acknowledge(message: &jetstream::Message, kind: AckKind) -> Result<(), NatsError> {
    wait("acknowledge", async {
        match kind {
            AckKind::Ack => message.double_ack().await,
            kind => message.ack_with(kind).await,
        }
        .map_err(|error| NatsError::failed("acknowledge", &error))
    })
}

/// A connection to one NATS server and its JetStream context.
#[derive(Clone)]
pub struct NatsClient {
    jetstream: jetstream::Context,
}

impl NatsClient {
    /// Connects to the server at `url` with the key `seed` names, as the
    /// endpoint of `endpoint`'s scope using `transport`.
    async fn connect(
        url: &str,
        seed: &str,
        endpoint: EventScope,
        transport: NatsTransport,
    ) -> Result<Self, NatsError> {
        Self::connect_with_timeout(url, seed, endpoint, transport, CONNECT_TIMEOUT).await
    }

    pub(crate) async fn connect_with_timeout(
        url: &str,
        seed: &str,
        endpoint: EventScope,
        transport: NatsTransport,
        timeout: Duration,
    ) -> Result<Self, NatsError> {
        let effective = timeout.min(CONNECT_TIMEOUT);
        let options = async_nats::ConnectOptions::new()
            .nkey(seed.to_owned())
            .connection_timeout(effective)
            .name("instrukt");
        let options = match transport {
            NatsTransport::Plain => options,
            NatsTransport::TlsFirst => {
                // Ensure the aws_lc_rs CryptoProvider is installed before rustls builds a
                // ClientConfig so TLS connections use the workspace's chosen provider.
                instrukt_outside::http::ensure_crypto_provider();
                // Negotiate TLS before reading NATS INFO and ignore backend
                // connect_urls behind a TLS-terminating TCP edge.
                options.tls_first().ignore_discovered_servers()
            }
        };
        let client = tokio::time::timeout(effective, options.connect(url))
            .await
            .map_err(|_| NatsError::Failed {
                what: "connect",
                detail: "NATS connection timed out within deadline".into(),
            })?
            .map_err(|source| NatsError::Connect { endpoint, source })?;
        Ok(Self {
            jetstream: jetstream::new(client),
        })
    }

    /// Underlying Core NATS client for deadline-bounded request/reply and
    /// exact-subject subscriptions.
    pub fn core_client(&self) -> async_nats::Client {
        self.jetstream.client().clone()
    }

    /// Async JetStream publish waiting for stream `PubAck` within `timeout`.
    pub async fn publish_within(
        &self,
        subject: &str,
        headers: HeaderMap,
        payload: Vec<u8>,
        timeout: Duration,
    ) -> Result<PublishAck, NatsError> {
        tokio::time::timeout(timeout, async {
            self.jetstream
                .publish_with_headers(subject.to_owned(), headers, payload.into())
                .await
                .map_err(|error| NatsError::answered("publish", error))?
                .await
                .map_err(|error| NatsError::answered("publish", error))
        })
        .await
        .map_err(|_| NatsError::Failed {
            what: "publish",
            detail: "JetStream publish acknowledgement timed out".into(),
        })?
    }

    /// Connects to the local server alone.
    pub fn connect_local(settings: &NatsSettings) -> Result<Self, NatsError> {
        wait(
            "connect",
            Self::connect(
                &settings.local,
                &settings.seed,
                EventScope::Local,
                NatsTransport::Plain,
            ),
        )
    }

    pub fn jetstream(&self) -> &jetstream::Context {
        &self.jetstream
    }

    /// Whether the server answers this key's JetStream account.
    pub fn health(&self) -> Result<(), NatsError> {
        wait("account", async {
            self.jetstream
                .query_account()
                .await
                .map(drop)
                .map_err(|error| NatsError::of("account", &error))
        })
    }

    /// The name the server gave itself when the connection was made.
    pub fn server_name(&self) -> String {
        self.jetstream.client().server_info().server_name
    }

    /// The most bytes the server accepts in one message, headers included.
    pub fn max_payload(&self) -> usize {
        self.jetstream.client().max_payload()
    }

    /// Creates the stream `config` names, or brings an existing one to
    /// `config`; repeating it changes nothing.
    pub fn ensure_stream(&self, config: stream::Config) -> Result<stream::Info, NatsError> {
        wait("stream", async {
            self.jetstream
                .create_or_update_stream(config)
                .await
                .map_err(|error| NatsError::answered("stream", error))
        })
    }

    /// Creates a missing stream `config` without modifying an existing one.
    pub fn create_stream(&self, config: stream::Config) -> Result<stream::Info, NatsError> {
        wait("create stream", async {
            let mut created = self
                .jetstream
                .create_stream(config)
                .await
                .map_err(|error| NatsError::answered("create stream", error))?;
            created
                .info()
                .await
                .cloned()
                .map_err(|error| NatsError::of("create stream", &error))
        })
    }

    /// Connects directly to a validated TLS-first cluster NATS endpoint within
    /// `timeout`. Refuses plaintext `nats://` endpoints and never falls back to
    /// a local server.
    pub async fn connect_cluster_tls_within(
        cluster: &instrukt_core::config::NatsClusterEndpoint,
        seed: &str,
        timeout: Duration,
    ) -> Result<Self, NatsError> {
        if cluster.transport() != NatsTransport::TlsFirst {
            return Err(NatsError::Failed {
                what: "cluster tls",
                detail: "strict cluster NATS transport requires TLS-first (`tls://`) nats.cluster.url; plaintext `nats://` is refused".into(),
            });
        }
        Self::connect_with_timeout(
            cluster.url(),
            seed,
            EventScope::Cluster,
            NatsTransport::TlsFirst,
            timeout,
        )
        .await
    }

    /// Stream `name`'s information, `None` when it does not exist.
    pub fn stream_info(&self, name: &str) -> Result<Option<stream::Info>, NatsError> {
        wait("stream info", async {
            match self.jetstream.get_stream(name).await {
                Ok(mut stream) => stream
                    .info()
                    .await
                    .map(|info| Some(info.clone()))
                    .map_err(|error| NatsError::of("stream info", &error)),
                Err(error) => match NatsError::answered("stream info", error) {
                    error if error.refusal() == Some(ErrorCode::STREAM_NOT_FOUND) => Ok(None),
                    error => Err(error),
                },
            }
        })
    }

    /// Creates the durable consumer `config` names on `stream`, or brings an
    /// existing one whose settings differ to `config`: the server's create
    /// or update of a durable consumer, keeping an existing one's position.
    pub fn ensure_consumer(
        &self,
        stream: &str,
        config: consumer::pull::Config,
    ) -> Result<consumer::Info, NatsError> {
        wait("consumer", async {
            let mut ensured = self
                .stream(stream)
                .await?
                .create_consumer(config)
                .await
                .map_err(|error| NatsError::answered("consumer", error))?;
            ensured
                .info()
                .await
                .cloned()
                .map_err(|error| NatsError::of("consumer", &error))
        })
    }

    /// Consumer `name` of `stream`'s information, `None` when either does
    /// not exist.
    pub fn consumer_info(
        &self,
        stream: &str,
        name: &str,
    ) -> Result<Option<consumer::Info>, NatsError> {
        wait("consumer info", async {
            let missing = |error: &NatsError| {
                matches!(
                    error.refusal(),
                    Some(ErrorCode::CONSUMER_NOT_FOUND | ErrorCode::STREAM_NOT_FOUND)
                )
            };
            let stream = match self.stream(stream).await {
                Ok(stream) => stream,
                Err(error) if missing(&error) => return Ok(None),
                Err(error) => return Err(error),
            };
            match stream.consumer_info(name).await {
                Ok(info) => Ok(Some(info)),
                Err(error) => match NatsError::answered("consumer info", error) {
                    error if missing(&error) => Ok(None),
                    error => Err(error),
                },
            }
        })
    }

    /// Publishes `payload` to `subject` with `headers` and waits for the
    /// stream to store it, or to name the message it already holds under
    /// the same identity.
    pub fn publish(
        &self,
        subject: &str,
        headers: HeaderMap,
        payload: Vec<u8>,
    ) -> Result<PublishAck, NatsError> {
        wait("publish", async {
            self.jetstream
                .publish_with_headers(subject.to_owned(), headers, payload.into())
                .await
                .map_err(|error| NatsError::answered("publish", error))?
                .await
                .map_err(|error| NatsError::answered("publish", error))
        })
    }

    /// Sends `payload` to `subject` outside any stream; it reaches only who
    /// listens there now.
    pub fn send(&self, subject: &str, payload: Vec<u8>) -> Result<(), NatsError> {
        let client = self.jetstream.client();
        wait("send", async {
            client
                .publish(subject.to_owned(), payload.into())
                .await
                .map_err(|error| NatsError::failed("send", &error))?;
            client
                .flush()
                .await
                .map_err(|error| NatsError::failed("send", &error))
        })
    }

    /// As [`Self::send`], naming `reply` as the place for an answer. When nobody
    /// listens at `subject`, the server says so there at once, with the
    /// status `NO_RESPONDERS`.
    pub fn send_for_reply(
        &self,
        subject: &str,
        reply: &str,
        payload: Vec<u8>,
    ) -> Result<(), NatsError> {
        let client = self.jetstream.client();
        wait("send", async {
            client
                .publish_with_reply(subject.to_owned(), reply.to_owned(), payload.into())
                .await
                .map_err(|error| NatsError::failed("send", &error))?;
            client
                .flush()
                .await
                .map_err(|error| NatsError::failed("send", &error))
        })
    }

    /// Listens at `subject` outside any stream, for [`Self::receive`].
    pub fn subscribe(&self, subject: &str) -> Result<async_nats::Subscriber, NatsError> {
        let client = self.jetstream.client();
        wait("subscribe", async {
            client
                .subscribe(subject.to_owned())
                .await
                .map_err(|error| NatsError::failed("subscribe", &error))
        })
    }

    /// The next message `subscriber` receives within `patience`: `None`
    /// when none came in time; a failure when the subscription ended or its
    /// connection was lost.
    pub fn receive(
        &self,
        subscriber: &mut async_nats::Subscriber,
        patience: Duration,
    ) -> Result<Option<async_nats::Message>, NatsError> {
        let client = self.jetstream.client();
        wait("receive", async {
            match tokio::time::timeout(patience, subscriber.next()).await {
                Ok(Some(message)) => Ok(Some(message)),
                Ok(None) => Err(NatsError::failed("receive", &"the subscription ended")),
                Err(_)
                    if client.connection_state() == async_nats::connection::State::Disconnected =>
                {
                    Err(NatsError::failed("receive", &"the connection was lost"))
                }
                Err(_) => Ok(None),
            }
        })
    }

    /// Up to `max` messages of consumer `name` on `stream`: those waiting
    /// now, or with `patience`, the first ones arriving within it.
    pub fn fetch(
        &self,
        stream: &str,
        name: &str,
        max: usize,
        patience: Option<Duration>,
    ) -> Result<Vec<jetstream::Message>, NatsError> {
        wait("fetch", async {
            let refused = |error: &(dyn std::error::Error + 'static)| NatsError::of("fetch", error);
            let consumer: consumer::PullConsumer = self
                .stream(stream)
                .await?
                .get_consumer(name)
                .await
                .map_err(|error| refused(&*error))?;
            let mut batch = match patience {
                None => consumer.fetch().max_messages(max).messages().await,
                Some(patience) => {
                    consumer
                        .batch()
                        .max_messages(max)
                        .expires(patience)
                        .messages()
                        .await
                }
            }
            .map_err(|error| refused(&error))?;
            let mut taken = Vec::new();
            while let Some(message) = batch.next().await {
                taken.push(message.map_err(|error| NatsError::failed("fetch", &error))?);
            }
            Ok(taken)
        })
    }

    /// `stream`'s message at `sequence`, `None` when it holds none there.
    pub fn message(&self, stream: &str, sequence: u64) -> Result<Option<StreamMessage>, NatsError> {
        wait("message", async {
            match self.stream(stream).await?.get_raw_message(sequence).await {
                Ok(message) => Ok(Some(message)),
                Err(error) => absent(NatsError::answered("message", error)),
            }
        })
    }

    /// `stream`'s latest message on `subject`, `None` when it holds none.
    pub fn last_message(
        &self,
        stream: &str,
        subject: &str,
    ) -> Result<Option<StreamMessage>, NatsError> {
        wait("last message", async {
            let stream = self.stream(stream).await?;
            match stream.get_last_raw_message_by_subject(subject).await {
                Ok(message) => Ok(Some(message)),
                Err(error) => absent(NatsError::answered("last message", error)),
            }
        })
    }

    /// Removes `stream`'s message at `sequence`; `false` when it was already
    /// removed, by another removal that took it first.
    pub fn delete_message(&self, stream: &str, sequence: u64) -> Result<bool, NatsError> {
        wait("delete message", async {
            let stream = self.stream(stream).await?;
            let refused = match stream.delete_message(sequence).await {
                Ok(deleted) => return Ok(deleted),
                Err(error) => NatsError::answered("delete message", error),
            };
            // The server's deletion failure covers more than a message that
            // is gone: only a message it no longer holds is a lost race.
            if refused.refusal() != Some(ErrorCode::STREAM_MESSAGE_DELETE_FAILED) {
                return Err(refused);
            }
            let gone = match stream.get_raw_message(sequence).await {
                Ok(_) => false,
                Err(error) => {
                    NatsError::answered("delete message", error).refusal()
                        == Some(ErrorCode::NO_MESSAGE_FOUND)
                }
            };
            if gone { Ok(false) } else { Err(refused) }
        })
    }

    /// Creates the bucket `config` names, or brings an existing one to it.
    pub fn ensure_bucket(&self, config: kv::Config) -> Result<(), NatsError> {
        wait("bucket", async {
            self.jetstream
                .create_or_update_key_value(config)
                .await
                .map(drop)
                .map_err(|error| NatsError::of("bucket", &error))
        })
    }

    /// Sets `key` in `bucket` to `value`.
    pub fn put(&self, bucket: &str, key: &str, value: Vec<u8>) -> Result<(), NatsError> {
        wait("put", async {
            self.bucket(bucket)
                .await?
                .put(key, value.into())
                .await
                .map(drop)
                .map_err(|error| NatsError::of("put", &error))
        })
    }

    /// Every key of `bucket` with its value, as found.
    pub fn entries(&self, bucket: &str) -> Result<Vec<(String, Vec<u8>)>, NatsError> {
        wait("entries", async {
            let store = self.bucket(bucket).await?;
            let keys: Vec<String> = store
                .keys()
                .await
                .map_err(|error| NatsError::of("entries", &error))?
                .collect::<Vec<_>>()
                .await
                .into_iter()
                .collect::<Result<_, _>>()
                .map_err(|error| NatsError::of("entries", &error))?;
            let mut entries = Vec::with_capacity(keys.len());
            for key in keys {
                let value = store
                    .get(&key)
                    .await
                    .map_err(|error| NatsError::of("entries", &error))?;
                if let Some(value) = value {
                    entries.push((key, value.to_vec()));
                }
            }
            Ok(entries)
        })
    }

    async fn stream(&self, name: &str) -> Result<stream::Stream<()>, NatsError> {
        self.jetstream
            .get_stream_no_info(name)
            .await
            .map_err(|error| NatsError::answered("stream", error))
    }

    /// Bucket `name`, looked up without creating it: a bucket that does not
    /// exist is refused with the server's own code, 10059.
    async fn bucket(&self, name: &str) -> Result<kv::Store, NatsError> {
        self.jetstream.get_key_value(name).await.map_err(|error| {
            // The lookup's answer travels in its kind, not among its causes.
            let lookup = (error.kind() == context::KeyValueErrorKind::GetBucket)
                .then(|| std::error::Error::source(&error))
                .flatten()
                .and_then(|source| source.downcast_ref::<context::GetStreamError>());
            match lookup {
                Some(lookup) => NatsError::answered_by("bucket", lookup),
                None => NatsError::of("bucket", &error),
            }
        })
    }
}

/// A missing message as `None`; any other failure as it is.
fn absent<T>(error: NatsError) -> Result<Option<T>, NatsError> {
    if error.refusal() == Some(ErrorCode::NO_MESSAGE_FOUND) {
        Ok(None)
    } else {
        Err(error)
    }
}

/// Whether this process reported the cluster fallback: it is reported once,
/// however many parts of the process reach the endpoints.
static FALLBACK_REPORTED: AtomicBool = AtomicBool::new(false);

/// The clients of both messaging endpoints, each connected on first use, so
/// one endpoint serves while the other cannot be reached. One connection
/// serves both when they name the same server, and when only the local
/// endpoint is configured; that fallback is reported the first time this
/// process takes it.
pub struct NatsEndpoints {
    settings: NatsSettings,
    local: Mutex<Option<NatsClient>>,
    cluster: Mutex<Option<NatsClient>>,
}

impl NatsEndpoints {
    /// The endpoints `settings` name; nothing is connected yet.
    pub fn new(settings: NatsSettings) -> Self {
        Self {
            settings,
            local: Mutex::new(None),
            cluster: Mutex::new(None),
        }
    }

    /// The address `scope`'s endpoint is reached at.
    pub fn url(&self, scope: EventScope) -> &str {
        match (scope, self.settings.cluster.as_ref()) {
            (EventScope::Cluster, Some(cluster)) => cluster.url(),
            _ => &self.settings.local,
        }
    }

    /// The client of `scope`'s endpoint, connecting it now when it is not
    /// yet; a failed connection is tried again by the next call.
    pub fn endpoint(&self, scope: EventScope) -> Result<NatsClient, NatsError> {
        let local = self.settings.local.as_str();
        let (slot, url, endpoint, transport) = match (scope, self.settings.cluster.as_ref()) {
            (EventScope::Cluster, Some(cluster))
                if cluster.transport() == NatsTransport::TlsFirst || cluster.url() != local =>
            {
                (
                    &self.cluster,
                    cluster.url(),
                    EventScope::Cluster,
                    cluster.transport(),
                )
            }
            (EventScope::Cluster, Some(_)) => {
                (&self.local, local, EventScope::Local, NatsTransport::Plain)
            }
            (EventScope::Cluster, None) => {
                if !FALLBACK_REPORTED.swap(true, Ordering::Relaxed) {
                    tracing::warn!(
                        event = "cluster_nats_fallback",
                        "the cluster NATS endpoint is unconfigured; cluster events use the local server"
                    );
                }
                (&self.local, local, EventScope::Local, NatsTransport::Plain)
            }
            (EventScope::Local, _) => (&self.local, local, EventScope::Local, NatsTransport::Plain),
        };
        let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(client) = slot.as_ref() {
            return Ok(client.clone());
        }
        let client = wait(
            "connect",
            NatsClient::connect(url, &self.settings.seed, endpoint, transport),
        )?;
        *slot = Some(client.clone());
        Ok(client)
    }

    /// Connect or reuse the local NATS endpoint within `timeout` (async, off
    /// blocking loops).
    pub async fn local_endpoint_within(&self, timeout: Duration) -> Result<NatsClient, NatsError> {
        {
            let slot = self.local.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(client) = slot.as_ref() {
                return Ok(client.clone());
            }
        }
        let client = NatsClient::connect_with_timeout(
            &self.settings.local,
            &self.settings.seed,
            EventScope::Local,
            NatsTransport::Plain,
            timeout,
        )
        .await?;
        let mut slot = self.local.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(slot.get_or_insert(client).clone())
    }

    /// Connect or reuse the remote cluster NATS endpoint over strict TLS-first
    /// within `timeout`. Strictly refuses missing cluster configuration and
    /// plaintext `nats://` endpoints (never falls back to local NATS).
    pub async fn cluster_tls_endpoint_within(
        &self,
        timeout: Duration,
    ) -> Result<NatsClient, NatsError> {
        let cluster = self.settings.cluster.as_ref().ok_or_else(|| NatsError::Failed {
            what: "cluster tls",
            detail: "strict cluster NATS transport requires a configured TLS-first nats.cluster.url; local fallback is refused".into(),
        })?;
        if cluster.transport() == NatsTransport::TlsFirst {
            let slot = self.cluster.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(client) = slot.as_ref() {
                return Ok(client.clone());
            }
        }
        let client =
            NatsClient::connect_cluster_tls_within(cluster, &self.settings.seed, timeout).await?;
        let mut slot = self.cluster.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(slot.get_or_insert(client).clone())
    }
}
