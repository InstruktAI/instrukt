//! Real, disposable NATS server on a free loopback port, killed when dropped.

use std::fmt;
use std::fs::File;
use std::io::{self, ErrorKind, Read, Seek, SeekFrom};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use async_nats::jetstream;
use tempfile::TempDir;

const STARTUP_TIMEOUT: Duration = Duration::from_secs(10);
const PROBE_TIMEOUT: Duration = Duration::from_millis(200);
const STDERR_CAPTURE_LIMIT: usize = 8 * 1024;

pub struct NatsServer {
    /// The seed of each computer's key, by its machine id, on a server that
    /// grants every key its own rights.
    seeds: std::collections::BTreeMap<String, String>,
    pub url: String,
    child: Child,
    args: Vec<String>,
    port: u16,
    _store: Option<TempDir>,
    _port_hold: Option<PortHold>,
}

/// Keeps the kernel from giving a loopback port to any other socket, whether a
/// server runs on it or not, by holding an established connection whose local
/// end is that port. A port in use is never picked as a free one, while a
/// server that sets `SO_REUSEADDR`, as nats-server does, binds beside its
/// connections. Connecting to the port with no server on it is refused, as
/// without a hold. A bound socket that never listens cannot replace the
/// connection: on macOS it blocks the server or leaves connection attempts
/// unanswered.
struct PortHold {
    _server_end: TcpStream,
    _client_end: TcpStream,
}

impl PortHold {
    /// Holds a free port, returned with the hold.
    fn new() -> (Self, u16) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let client_end = TcpStream::connect(address).unwrap();
        let (server_end, _) = listener.accept().unwrap();
        let hold = Self {
            _server_end: server_end,
            _client_end: client_end,
        };
        (hold, address.port())
    }
}

/// What a durable reader's server shows of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reader {
    /// Messages delivered and not yet acknowledged.
    pub in_flight: u64,
    /// Messages after the reader's position not yet delivered.
    pub unread: u64,
    /// The stream sequence up to which every message was acknowledged.
    pub position: u64,
    /// Every delivery the reader made, repeats included.
    pub deliveries: u64,
}

impl NatsServer {
    /// A server with JetStream on, its store in a temporary directory and no
    /// authentication.
    pub fn new() -> Self {
        let store = tempfile::Builder::new()
            .prefix("instrukt-nats-")
            .tempdir()
            .unwrap();
        let (port_hold, port) = PortHold::new();
        let args = vec![
            "-a".into(),
            "127.0.0.1".into(),
            "-p".into(),
            port.to_string(),
            "-js".into(),
            "-sd".into(),
            store.path().display().to_string(),
        ];
        let child = start(&args, port)
            .unwrap_or_else(|failure| panic!("disposable NATS failed to start: {failure}"));
        NatsServer {
            seeds: std::collections::BTreeMap::new(),
            url: format!("nats://127.0.0.1:{port}"),
            child,
            args,
            port,
            _store: Some(store),
            _port_hold: Some(port_hold),
        }
    }

    /// A server started from `config`, whose client listener is `port`.
    pub fn from_config(config: &Path, port: u16) -> Self {
        let args = vec!["-c".into(), config.display().to_string()];
        let child = start(&args, port).unwrap_or_else(|failure| {
            panic!(
                "disposable NATS from {} failed to start: {failure}",
                config.display()
            )
        });
        NatsServer {
            seeds: std::collections::BTreeMap::new(),
            url: format!("nats://127.0.0.1:{port}"),
            child,
            args,
            port,
            _store: None,
            _port_hold: None,
        }
    }

    /// A server with JetStream on and explicit per-computer NKey authorization
    /// admitting only `public_keys`. The generated `nats.conf` and JetStream
    /// store live in a temporary directory owned until `Drop`.
    pub fn with_authorized_keys(public_keys: &[&str]) -> Self {
        let store = tempfile::Builder::new()
            .prefix("instrukt-nats-auth-")
            .tempdir()
            .unwrap();
        let js_dir = store
            .path()
            .join("js")
            .display()
            .to_string()
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        let users = public_keys
            .iter()
            .map(|key| format!("    {{ nkey: \"{key}\" }}"))
            .collect::<Vec<_>>()
            .join("\n");
        let (port_hold, port) = PortHold::new();
        let conf_path = store.path().join("nats.conf");
        std::fs::write(
            &conf_path,
            format!(
                "host: \"127.0.0.1\"\nport: {port}\njetstream {{\n  store_dir: \"{js_dir}\"\n}}\nauthorization {{\n  users: [\n{users}\n  ]\n}}\n"
            ),
        )
        .unwrap();
        let args = vec!["-c".into(), conf_path.display().to_string()];
        let child = start(&args, port).unwrap_or_else(|failure| {
            panic!("disposable authorized NATS failed to start: {failure}")
        });
        NatsServer {
            seeds: std::collections::BTreeMap::new(),
            url: format!("nats://127.0.0.1:{port}"),
            child,
            args,
            port,
            _store: Some(store),
            _port_hold: Some(port_hold),
        }
    }

    /// A server the developer's `computers` share, by their machine ids. Each
    /// key may do what the platform needs of a developer's own computer, and
    /// speak and listen as itself alone.
    pub fn shared_by(computers: &[&str]) -> Self {
        let store = tempfile::Builder::new()
            .prefix("instrukt-nats-shared-")
            .tempdir()
            .unwrap();
        let mut seeds = std::collections::BTreeMap::new();
        let mut users = String::new();
        for computer in computers {
            let key = nkeys::KeyPair::new_user();
            let id = instrukt_core::machine::MachineId::parse(computer).unwrap();
            let own = instrukt_runner::transport::peers::rights(&id);
            let shared = [
                "instrukt.local.>",
                "instrukt.cluster.>",
                "instrukt.fleet.>",
                "instrukt.relay.>",
            ];
            let publish = ["$JS.API.>", "$JS.ACK.>", "$KV.>"];
            let quoted = |subjects: Vec<&str>| {
                let quoted: Vec<String> = subjects
                    .iter()
                    .map(|subject| format!("{subject:?}"))
                    .collect();
                quoted.join(", ")
            };
            let speak = own.publish.iter().map(String::as_str);
            let hear = own.subscribe.iter().map(String::as_str);
            users.push_str(&format!(
                "    {{ nkey: {:?}, permissions: {{ publish: [{}], subscribe: [{}] }} }}\n",
                key.public_key(),
                quoted(shared.into_iter().chain(publish).chain(speak).collect()),
                quoted(shared.into_iter().chain(["_INBOX.>"]).chain(hear).collect()),
            ));
            seeds.insert((*computer).to_owned(), key.seed().unwrap());
        }
        let (port_hold, port) = PortHold::new();
        let config = store.path().join("nats.conf");
        std::fs::write(
            &config,
            format!(
                "host: \"127.0.0.1\"\nport: {port}\njetstream {{ store_dir: {:?} }}\nauthorization {{ users: [\n{users}] }}\n",
                store.path().join("js")
            ),
        )
        .unwrap();
        let args = vec!["-c".into(), config.display().to_string()];
        let child = start(&args, port)
            .unwrap_or_else(|failure| panic!("disposable shared NATS failed to start: {failure}"));
        NatsServer {
            seeds,
            url: format!("nats://127.0.0.1:{port}"),
            child,
            args,
            port,
            _store: Some(store),
            _port_hold: Some(port_hold),
        }
    }

    /// The seed of the key of `computer`, on a server that grants rights.
    pub fn seed(&self, computer: &str) -> Option<&str> {
        self.seeds.get(computer).map(String::as_str)
    }

    /// A connection with the key of `computer`.
    pub fn client_of(&self, computer: &str) -> instrukt_runner::transport::NatsClient {
        client_with_seed(&self.url, self.seed(computer).unwrap())
    }

    /// The loopback TCP port this server listens on.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The global layer's `nats` declaration naming this server as `env`'s
    /// local endpoint and `cluster`, when given, as its cluster endpoint:
    /// homes share one cluster server by naming the same one. A fresh key
    /// for the home is kept in its `secrets.env`, once; these servers admit
    /// any key.
    pub fn declaration(&self, env: &super::TestEnv, cluster: Option<&NatsServer>) -> String {
        let home = instrukt_core::home::Home::at_user_home(env.home().into());
        if instrukt_core::config::resolve_secret(&home, "${INSTRUKT_NATS_SEED}").is_err() {
            let seed = nkeys::KeyPair::new_user().seed().unwrap();
            instrukt_core::config::set_secret(&home, "INSTRUKT_NATS_SEED", &seed).unwrap();
        }
        let cluster = cluster.map_or(String::new(), |server| {
            format!("  cluster: {{url: '{}'}}\n", server.url)
        });
        format!(
            "nats:\n  local: {{url: '{}'}}\n  seed: '${{INSTRUKT_NATS_SEED}}'\n{cluster}",
            self.url
        )
    }

    /// Stops the server gracefully, its port and store kept for
    /// [`Self::restart`].
    pub fn stop(&mut self) {
        nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(i32::try_from(self.child.id()).unwrap()),
            nix::sys::signal::Signal::SIGTERM,
        )
        .unwrap();
        self.child.wait().unwrap();
    }

    /// Starts the stopped server again on its port and store.
    pub fn restart(&mut self) {
        assert!(
            self.child.try_wait().unwrap().is_some(),
            "stop this disposable server before restarting it"
        );
        self.child = start(&self.args, self.port)
            .unwrap_or_else(|failure| panic!("disposable NATS failed to restart: {failure}"));
    }

    fn run<T>(&self, operation: impl AsyncFnOnce(jetstream::Context) -> T) -> T {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let client = async_nats::connect(self.url.as_str()).await.unwrap();
            operation(jetstream::new(client)).await
        })
    }

    /// Publishes `payload` to `subject` under message identity `id`; the
    /// stream drops a repeat of it. Returns the stream sequence.
    pub fn publish(&self, subject: &str, id: &str, payload: &[u8]) -> u64 {
        let payload = payload.to_vec();
        self.run(async move |js| {
            let mut headers = async_nats::HeaderMap::new();
            headers.insert(async_nats::header::NATS_MESSAGE_ID, id);
            js.publish_with_headers(subject.to_owned(), headers, payload.into())
                .await
                .unwrap()
                .await
                .unwrap()
                .sequence
        })
    }

    /// Shortens the duplicate window on a disposable stream for expiry tests.
    pub fn shorten_duplicate_window(&self, stream: &str) {
        self.run(async move |js| {
            let mut stream = js.get_stream(stream).await.unwrap();
            let mut config = stream.info().await.unwrap().config.clone();
            assert_eq!(
                config.duplicate_window,
                Duration::from_secs(7 * 24 * 60 * 60)
            );
            config.duplicate_window = Duration::from_millis(200);
            js.update_stream(config).await.unwrap();
        });
    }

    /// Has the server offer again, now, what reader `name` of `stream` has in
    /// flight, as it does by itself once the reader's acknowledgement wait has
    /// passed. For a reader whose runner died; the next runner restores the
    /// wait. Each message counts one delivery more.
    pub fn offer_again(&self, stream: &str, name: &str) {
        self.run(async move |js| {
            use futures_util::StreamExt;
            let stream = js.get_stream(stream).await.unwrap();
            let info = stream.consumer_info(name).await.unwrap();
            let mut config = info.config;
            config.ack_wait = Duration::from_millis(100);
            stream.update_consumer(config).await.unwrap();
            let reader: jetstream::consumer::PullConsumer =
                stream.get_consumer(name).await.unwrap();
            let offered: Vec<_> = reader
                .batch()
                .max_messages(info.num_ack_pending)
                .expires(Duration::from_secs(5))
                .messages()
                .await
                .unwrap()
                .collect()
                .await;
            assert_eq!(offered.len(), info.num_ack_pending);
            for message in offered {
                message
                    .unwrap()
                    .ack_with(jetstream::AckKind::Nak(None))
                    .await
                    .unwrap();
            }
            js.client().flush().await.unwrap();
        });
    }

    /// The messages `stream` holds, oldest first; none when it does not exist.
    pub fn messages(&self, stream: &str) -> Vec<Vec<u8>> {
        self.run(async move |js| {
            let Ok(mut stream) = js.get_stream(stream).await else {
                return Vec::new();
            };
            let state = stream.info().await.unwrap().state.clone();
            let mut messages = Vec::new();
            if state.messages == 0 {
                return messages;
            }
            for sequence in state.first_sequence..=state.last_sequence {
                if let Ok(message) = stream.get_raw_message(sequence).await {
                    messages.push(message.payload.to_vec());
                }
            }
            messages
        })
    }

    /// The durable reader `name` of `stream`, when it exists.
    pub fn reader(&self, stream: &str, name: &str) -> Option<Reader> {
        self.run(async move |js| {
            let stream = js.get_stream(stream).await.ok()?;
            let info = stream.consumer_info(name).await.ok()?;
            Some(Reader {
                in_flight: u64::try_from(info.num_ack_pending).unwrap(),
                unread: info.num_pending,
                position: info.ack_floor.stream_sequence,
                deliveries: info.delivered.consumer_sequence,
            })
        })
    }

    /// Takes the next message of reader `name` on `stream` `times` times,
    /// each attempt ending without an outcome and asking for the message
    /// again: with as many attempts as the reader allows, the server gives
    /// up on it.
    pub fn exhaust(&self, stream: &str, name: &str, times: u32) {
        self.run(async move |js| {
            use futures_util::StreamExt;
            let consumer: jetstream::consumer::PullConsumer = js
                .get_stream(stream)
                .await
                .unwrap()
                .get_consumer(name)
                .await
                .unwrap();
            for _ in 0..times {
                // A request to deliver again is not confirmed: wait for it.
                let mut batch = consumer
                    .batch()
                    .max_messages(1)
                    .expires(Duration::from_secs(5))
                    .messages()
                    .await
                    .unwrap();
                let message = batch.next().await.unwrap().unwrap();
                message
                    .ack_with(jetstream::AckKind::Nak(None))
                    .await
                    .unwrap();
            }
            // The last request reaches the server before the connection ends.
            js.client().flush().await.unwrap();
        });
    }

    /// Removes `stream`'s message at `sequence`, as the stream's bound
    /// discards it.
    pub fn discard(&self, stream: &str, sequence: u64) {
        self.run(async move |js| {
            assert!(
                js.get_stream(stream)
                    .await
                    .unwrap()
                    .delete_message(sequence)
                    .await
                    .unwrap()
            );
        });
    }
}

/// A blocking client of the server at `url`, through the runner's own
/// bridge; these servers admit any key.
pub fn client(url: &str) -> instrukt_runner::transport::NatsClient {
    client_with_seed(url, &nkeys::KeyPair::new_user().seed().unwrap())
}

/// A blocking client of the plain local server at `url`, authenticated with
/// `seed`, through the runner's own bridge.
pub fn client_with_seed(url: &str, seed: &str) -> instrukt_runner::transport::NatsClient {
    instrukt_runner::transport::NatsClient::connect_local(&instrukt_core::config::NatsSettings {
        local: url.to_owned(),
        cluster: None,
        seed: seed.to_owned(),
    })
    .unwrap()
}

/// Ephemeral test PKI for TLS-terminating TCP proxy fixtures: one trusted CA
/// written to a temporary PEM file for child `SSL_CERT_FILE`, plus an
/// unrelated untrusted CA for negative verification tests.
pub struct TlsTestPki {
    trusted_ca: rcgen::CertifiedIssuer<'static, rcgen::KeyPair>,
    untrusted_ca: rcgen::CertifiedIssuer<'static, rcgen::KeyPair>,
    ca_file: std::path::PathBuf,
    _dir: TempDir,
}

impl TlsTestPki {
    pub fn new() -> Self {
        let dir = tempfile::Builder::new()
            .prefix("instrukt-tls-pki-")
            .tempdir()
            .unwrap();
        let trusted_ca = generate_ca("instrukt-test-trusted-ca");
        let untrusted_ca = generate_ca("instrukt-test-untrusted-ca");
        let ca_file = dir.path().join("trusted-ca.pem");
        std::fs::write(&ca_file, trusted_ca.pem()).unwrap();
        Self {
            trusted_ca,
            untrusted_ca,
            ca_file,
            _dir: dir,
        }
    }

    /// Path to the trusted CA PEM file for `SSL_CERT_FILE`.
    pub fn ca_cert_path(&self) -> &Path {
        &self.ca_file
    }

    /// Starts a TLS-terminating proxy forwarding to `backend_port` with a leaf
    /// certificate for `dns_name` signed by this fixture's trusted CA.
    pub fn trusted_proxy(&self, backend_port: u16, dns_name: &str) -> LoopbackProxy {
        let (chain, key) = issue_leaf(&self.trusted_ca, dns_name);
        LoopbackProxy::start_tls(backend_port, chain, key)
    }

    /// Starts a TLS-terminating proxy forwarding to `backend_port` with a leaf
    /// certificate for `dns_name` signed by an unrelated untrusted CA.
    pub fn untrusted_proxy(&self, backend_port: u16, dns_name: &str) -> LoopbackProxy {
        let (chain, key) = issue_leaf(&self.untrusted_ca, dns_name);
        LoopbackProxy::start_tls(backend_port, chain, key)
    }
}

fn generate_ca(common_name: &str) -> rcgen::CertifiedIssuer<'static, rcgen::KeyPair> {
    let mut params = rcgen::CertificateParams::default();
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    params.key_usages = vec![
        rcgen::KeyUsagePurpose::KeyCertSign,
        rcgen::KeyUsagePurpose::CrlSign,
    ];
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, common_name);
    let key = rcgen::KeyPair::generate().unwrap();
    rcgen::CertifiedIssuer::self_signed(params, key).unwrap()
}

fn issue_leaf(
    issuer: &rcgen::CertifiedIssuer<'static, rcgen::KeyPair>,
    dns_name: &str,
) -> (
    Vec<rustls::pki_types::CertificateDer<'static>>,
    rustls::pki_types::PrivateKeyDer<'static>,
) {
    let mut params = rcgen::CertificateParams::new(vec![dns_name.to_owned()]).unwrap();
    params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = params.signed_by(&key, issuer).unwrap();
    let chain = vec![cert.der().clone(), issuer.der().clone()];
    let private_key = rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into());
    (chain, private_key)
}

#[derive(Clone)]
enum ForwardMode {
    Tls(tokio_rustls::TlsAcceptor),
    Plaintext,
}

fn localhost_ips() -> Vec<IpAddr> {
    let mut unique = Vec::new();
    for addr in ("localhost", 0).to_socket_addrs().unwrap() {
        let ip = addr.ip();
        if !unique.contains(&ip) {
            unique.push(ip);
        }
    }
    unique
}

/// Every loopback socket address that `localhost` resolves to on this host,
/// plus IPv4 and IPv6 loopback whenever the host can bind them.
pub fn localhost_probe_addrs(port: u16) -> Vec<SocketAddr> {
    let mut ips = localhost_ips();
    let ipv4 = IpAddr::V4(Ipv4Addr::LOCALHOST);
    if !ips.contains(&ipv4) {
        ips.push(ipv4);
    }
    let ipv6 = IpAddr::V6(Ipv6Addr::LOCALHOST);
    if !ips.contains(&ipv6) && TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).is_ok() {
        ips.push(ipv6);
    }
    ips.into_iter()
        .map(|ip| SocketAddr::new(ip, port))
        .collect()
}

async fn bind_localhost_listeners() -> (u16, Vec<tokio::net::TcpListener>) {
    let ipv4 = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let ipv6 = IpAddr::V6(Ipv6Addr::LOCALHOST);
    let mut required = vec![ipv4];
    for ip in localhost_ips() {
        if !required.contains(&ip) {
            required.push(ip);
        }
    }
    let ipv6_required = required.contains(&ipv6);

    for _ in 0..16 {
        let primary = match tokio::net::TcpListener::bind((required[0], 0)).await {
            Ok(listener) => listener,
            Err(err) if err.kind() == ErrorKind::AddrInUse => continue,
            Err(err) => panic!("failed to bind loopback listener on {}: {err}", required[0]),
        };
        let port = primary.local_addr().unwrap().port();
        let mut listeners = vec![primary];
        let mut addr_in_use = false;

        for &ip in &required[1..] {
            match tokio::net::TcpListener::bind((ip, port)).await {
                Ok(listener) => listeners.push(listener),
                Err(err) if err.kind() == ErrorKind::AddrInUse => {
                    addr_in_use = true;
                    break;
                }
                Err(err) => {
                    panic!("failed to bind required localhost address {ip}:{port}: {err}");
                }
            }
        }
        if addr_in_use {
            continue;
        }

        if !ipv6_required {
            match tokio::net::TcpListener::bind((ipv6, port)).await {
                Ok(listener) => listeners.push(listener),
                Err(err) if err.kind() == ErrorKind::AddrInUse => continue,
                Err(_) => {
                    // IPv6 loopback is unavailable on this host and `localhost` does not resolve to it.
                }
            }
        }

        return (port, listeners);
    }

    panic!("loopback proxy found no shared free port across localhost addresses in 16 tries");
}

async fn forward_connection(
    mut stream: tokio::net::TcpStream,
    backend_port: u16,
    mode: ForwardMode,
) {
    match mode {
        ForwardMode::Tls(acceptor) => {
            let Ok(mut tls_stream) = acceptor.accept(stream).await else {
                return;
            };
            let Ok(mut backend) = tokio::net::TcpStream::connect(("127.0.0.1", backend_port)).await
            else {
                return;
            };
            let _ = tokio::io::copy_bidirectional(&mut tls_stream, &mut backend).await;
        }
        ForwardMode::Plaintext => {
            let Ok(mut backend) = tokio::net::TcpStream::connect(("127.0.0.1", backend_port)).await
            else {
                return;
            };
            let _ = tokio::io::copy_bidirectional(&mut stream, &mut backend).await;
        }
    }
}

/// Real loopback TCP proxy binding every address `localhost` resolves to on a
/// single shared port (and IPv6 loopback when the host supports it), forwarding
/// TLS-terminated or plaintext streams to a backend NATS server on `127.0.0.1`.
/// Stops its listeners and runtime on `Drop`.
pub struct LoopbackProxy {
    pub port: u16,
    shutdown: Option<tokio::sync::watch::Sender<bool>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl LoopbackProxy {
    /// Starts a plaintext TCP forwarder to `backend_port` on every `localhost`
    /// loopback address.
    pub fn plaintext(backend_port: u16) -> Self {
        Self::start(backend_port, ForwardMode::Plaintext)
    }

    fn start_tls(
        backend_port: u16,
        cert_chain: Vec<rustls::pki_types::CertificateDer<'static>>,
        key: rustls::pki_types::PrivateKeyDer<'static>,
    ) -> Self {
        instrukt_outside::http::ensure_crypto_provider();
        let config = rustls::ServerConfig::builder_with_provider(std::sync::Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(cert_chain, key)
        .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(config));
        Self::start(backend_port, ForwardMode::Tls(acceptor))
    }

    fn start(backend_port: u16, mode: ForwardMode) -> Self {
        let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<u16>(1);
        let thread = std::thread::Builder::new()
            .name("test-loopback-proxy".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                runtime.block_on(async move {
                    let (port, listeners) = bind_localhost_listeners().await;
                    let _ = ready_tx.send(port);
                    let mut accept_tasks = tokio::task::JoinSet::new();
                    for listener in listeners {
                        let mut shutdown_rx = shutdown_rx.clone();
                        let mode = mode.clone();
                        accept_tasks.spawn(async move {
                            loop {
                                tokio::select! {
                                    changed = shutdown_rx.changed() => {
                                        if changed.is_err() || *shutdown_rx.borrow() {
                                            break;
                                        }
                                    }
                                    accepted = listener.accept() => {
                                        let Ok((stream, _)) = accepted else { break };
                                        let mode = mode.clone();
                                        tokio::spawn(async move {
                                            forward_connection(stream, backend_port, mode).await;
                                        });
                                    }
                                }
                            }
                        });
                    }
                    while accept_tasks.join_next().await.is_some() {}
                });
                runtime.shutdown_timeout(Duration::from_millis(200));
            })
            .unwrap();
        let port = ready_rx.recv().unwrap();
        Self {
            port,
            shutdown: Some(shutdown_tx),
            thread: Some(thread),
        }
    }

    /// Explicit TLS-first URL targeting this proxy via `localhost`.
    pub fn tls_url(&self) -> String {
        format!("tls://localhost:{}", self.port)
    }
}

impl Drop for LoopbackProxy {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(true);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Probes an explicit TLS-first NATS endpoint at a specific loopback socket
/// address while verifying the server certificate against `server_name` and
/// `ca_cert_path`.
pub fn probe_tls_first(
    addr: std::net::SocketAddr,
    server_name: &str,
    ca_cert_path: &Path,
    seed: &str,
) -> Result<(), async_nats::ConnectError> {
    instrukt_outside::http::ensure_crypto_provider();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let client = async_nats::ConnectOptions::new()
            .nkey(seed.to_owned())
            .tls_first()
            .ignore_discovered_servers()
            .add_root_certificates(ca_cert_path.to_path_buf())
            .tls_server_name(server_name)
            .connection_timeout(Duration::from_secs(3))
            .connect(format!("tls://{addr}"))
            .await?;
        drop(client);
        Ok(())
    })
}

impl Drop for NatsServer {
    fn drop(&mut self) {
        if self.child.try_wait().unwrap().is_none() {
            self.child.kill().unwrap();
        }
        self.child.wait().unwrap();
    }
}

enum StartFailureKind {
    Exited(ExitStatus),
    TimedOut,
}

struct StartFailure {
    pid: u32,
    kind: StartFailureKind,
    port: u16,
    last_probe_error: Option<String>,
    stderr: String,
}

impl fmt::Display for StartFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            StartFailureKind::Exited(status) => {
                write!(f, "pid {} exited during startup ({status})", self.pid)?;
            }
            StartFailureKind::TimedOut => {
                write!(f, "pid {} timed out waiting for startup", self.pid)?;
            }
        }
        write!(f, " on 127.0.0.1:{}", self.port)?;
        if let Some(probe_error) = &self.last_probe_error {
            write!(f, "; last probe: {probe_error}")?;
        }
        if !self.stderr.is_empty() {
            write!(f, "; stderr: {}", self.stderr)?;
        }
        Ok(())
    }
}

/// Starts nats-server with `args` and waits for it to greet with NATS `INFO`
/// on `port`.
fn start(args: &[String], port: u16) -> Result<Child, StartFailure> {
    let (child, stderr_capture) = spawn_process(&super::tool_executable("nats-server"), args);
    wait_for_startup(child, stderr_capture, port, STARTUP_TIMEOUT, PROBE_TIMEOUT)
}

fn spawn_process(program: &Path, args: &[String]) -> (Child, File) {
    let stderr_capture = tempfile::tempfile().unwrap();
    let child_stderr = stderr_capture.try_clone().unwrap();
    let child = Command::new(program)
        .env_clear()
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::from(child_stderr))
        .spawn()
        .unwrap();
    (child, stderr_capture)
}

/// Waits for `child` to greet with NATS `INFO` on `port`. Every socket probe
/// is bounded by `probe_timeout` (capped by remaining `startup_timeout`),
/// `try_wait()` runs before and after failed probes so an exited child is
/// never masked by a silent peer, and a timed-out child is killed and reaped
/// before returning its captured stderr.
fn wait_for_startup(
    mut child: Child,
    mut stderr_capture: File,
    port: u16,
    startup_timeout: Duration,
    probe_timeout: Duration,
) -> Result<Child, StartFailure> {
    let pid = child.id();
    let probe_deadline = Instant::now() + startup_timeout;
    let mut last_probe_error: Option<String> = None;
    let mut exited: Option<ExitStatus> = None;
    let mut ready = false;

    let wait_result =
        instrukt_test_support::wait::wait_until("disposable NATS startup", startup_timeout, || {
            if let Some(status) = child.try_wait().unwrap() {
                exited = Some(status);
                return true;
            }

            let remaining = probe_deadline.saturating_duration_since(Instant::now());
            if !remaining.is_zero() {
                match probe_nats_greeting(port, probe_timeout.min(remaining)) {
                    Ok(()) => {
                        if let Some(status) = child.try_wait().unwrap() {
                            last_probe_error =
                                Some("peer greeted on target port, but child exited".to_owned());
                            exited = Some(status);
                        } else {
                            ready = true;
                        }
                        return true;
                    }
                    Err(err) => {
                        last_probe_error = Some(err.to_string());
                        if let Some(status) = child.try_wait().unwrap() {
                            exited = Some(status);
                            return true;
                        }
                    }
                }
            }
            false
        });

    if let Some(status) = exited {
        return Err(StartFailure {
            pid,
            kind: StartFailureKind::Exited(status),
            port,
            last_probe_error,
            stderr: read_captured_stderr(&mut stderr_capture),
        });
    }
    if ready && wait_result.is_ok() {
        return Ok(child);
    }
    if let Some(status) = child.try_wait().unwrap() {
        return Err(StartFailure {
            pid,
            kind: StartFailureKind::Exited(status),
            port,
            last_probe_error,
            stderr: read_captured_stderr(&mut stderr_capture),
        });
    }
    kill_and_reap(&mut child);
    Err(StartFailure {
        pid,
        kind: StartFailureKind::TimedOut,
        port,
        last_probe_error,
        stderr: read_captured_stderr(&mut stderr_capture),
    })
}

fn probe_nats_greeting(port: u16, timeout: Duration) -> io::Result<()> {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let probe_deadline = Instant::now() + timeout;
    let mut stream = TcpStream::connect_timeout(&addr, timeout)?;
    let mut greeting = [0_u8; 4];
    let mut filled = 0;
    while filled < greeting.len() {
        let remaining = probe_deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(
                ErrorKind::TimedOut,
                "timed out reading NATS INFO greeting",
            ));
        }
        stream.set_read_timeout(Some(remaining))?;
        match stream.read(&mut greeting[filled..]) {
            Ok(0) => {
                return Err(io::Error::new(
                    ErrorKind::UnexpectedEof,
                    "peer closed connection before NATS INFO greeting",
                ));
            }
            Ok(read) => filled += read,
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    if &greeting == b"INFO" {
        Ok(())
    } else {
        Err(io::Error::new(
            ErrorKind::InvalidData,
            format!("unexpected greeting bytes {greeting:?}"),
        ))
    }
}

fn kill_and_reap(child: &mut Child) {
    if child.try_wait().unwrap().is_none() {
        match child.kill() {
            Ok(()) => {}
            Err(err)
                if err.kind() == ErrorKind::InvalidInput
                    || err.raw_os_error() == Some(nix::errno::Errno::ESRCH as i32) => {}
            Err(err) => panic!(
                "failed to kill timed-out disposable NATS child {}: {err}",
                child.id()
            ),
        }
    }
    child.wait().unwrap_or_else(|err| {
        panic!(
            "failed to reap timed-out disposable NATS child {}: {err}",
            child.id()
        )
    });
}

fn read_captured_stderr(file: &mut File) -> String {
    if let Err(err) = file.seek(SeekFrom::Start(0)) {
        return format!("<failed to rewind stderr capture: {err}>");
    }
    let mut bytes = Vec::new();
    if let Err(err) = file
        .by_ref()
        .take(STDERR_CAPTURE_LIMIT as u64)
        .read_to_end(&mut bytes)
    {
        return format!("<failed to read stderr capture: {err}>");
    }
    String::from_utf8_lossy(&bytes).trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::{
        NatsServer, PROBE_TIMEOUT, PortHold, STARTUP_TIMEOUT, StartFailureKind, spawn_process,
        wait_for_startup,
    };
    use crate::common::{tool_executable, wait_until};
    use std::io::ErrorKind;
    use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn a_stopped_server_refuses_connections_and_keeps_its_port_for_the_restart() {
        let mut server = NatsServer::new();
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, server.port()));
        server.stop();
        let connection = TcpStream::connect(address);
        // Another process's socket asking for the port. Without SO_REUSEADDR
        // (std's listener sets it) the bind fails on any socket using the
        // port, as the kernel's own choice of a free port does.
        let other = tokio::net::TcpSocket::new_v4().unwrap();
        let claim = other.bind(address);
        server.restart();
        assert_eq!(
            (
                connection.unwrap_err().kind(),
                claim.unwrap_err().kind(),
                server.port()
            ),
            (
                ErrorKind::ConnectionRefused,
                ErrorKind::AddrInUse,
                address.port()
            )
        );
    }

    #[test]
    fn fixed_port_startup_detects_child_exit_behind_a_silent_accepting_peer() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let dir = tempfile::Builder::new()
            .prefix("instrukt-nats-silent-peer-")
            .tempdir()
            .unwrap();
        let started_marker = dir.path().join("started");
        let accepted_marker = dir.path().join("accepted");
        let marker_for_peer = accepted_marker.clone();
        let (release_tx, release_rx) = mpsc::channel::<()>();

        // Hold the accepted connection open without writing any bytes until the
        // test releases it; signal the child to exit only after the probe has
        // connected so the exit happens mid-probe rather than before poll 1.
        let peer = std::thread::spawn(move || {
            let (_stream, _) = listener.accept().unwrap();
            std::fs::write(&marker_for_peer, b"accepted").unwrap();
            release_rx.recv().unwrap();
        });

        let args = vec![
            "-c".into(),
            "echo started > \"$1\"; until [ -e \"$2\" ]; do :; done; echo 'address already in use' >&2; exit 1".into(),
            "sh".into(),
            started_marker.display().to_string(),
            accepted_marker.display().to_string(),
        ];
        let (child, stderr_capture) = spawn_process(&tool_executable("sh"), &args);
        wait_until("colliding child started", STARTUP_TIMEOUT, || {
            started_marker.exists()
        });
        let outcome = wait_for_startup(child, stderr_capture, port, STARTUP_TIMEOUT, PROBE_TIMEOUT);

        release_tx.send(()).unwrap();
        peer.join().unwrap();

        match outcome {
            Err(failure) => match failure.kind {
                StartFailureKind::Exited(status) => {
                    assert_eq!(status.code(), Some(1));
                    assert_eq!(failure.port, port);
                    insta::assert_snapshot!(failure.stderr, @"address already in use");
                }
                StartFailureKind::TimedOut => {
                    panic!("silent peer masked child exit until timeout: {failure}")
                }
            },
            Ok(_) => panic!("silent peer must not satisfy NATS INFO greeting"),
        }
    }

    #[test]
    fn timed_out_startup_kills_and_reaps_the_child_with_captured_stderr() {
        let dir = tempfile::Builder::new()
            .prefix("instrukt-nats-timeout-")
            .tempdir()
            .unwrap();
        let ready_marker = dir.path().join("stderr-written");
        let args = vec![
            "-c".into(),
            "echo 'broker startup stalled' >&2; echo ready > \"$1\"; exec \"$2\" 30".into(),
            "sh".into(),
            ready_marker.display().to_string(),
            tool_executable("sleep").display().to_string(),
        ];
        let (child, stderr_capture) = spawn_process(&tool_executable("sh"), &args);
        // Wait for the child to flush stderr and enter sleep before starting
        // the bounded timeout wait so child progress cannot race the deadline.
        wait_until("stalled child stderr written", STARTUP_TIMEOUT, || {
            ready_marker.exists()
        });

        let (_port_hold, port) = PortHold::new();
        let outcome = wait_for_startup(
            child,
            stderr_capture,
            port,
            Duration::from_millis(50),
            Duration::from_millis(20),
        );

        match outcome {
            Err(failure) => match failure.kind {
                StartFailureKind::TimedOut => {
                    assert_eq!(failure.port, port);
                    // Signal 0 returns ESRCH only after the process is both dead and reaped.
                    let pid = nix::unistd::Pid::from_raw(i32::try_from(failure.pid).unwrap());
                    assert_eq!(
                        nix::sys::signal::kill(pid, None),
                        Err(nix::errno::Errno::ESRCH)
                    );
                    insta::assert_snapshot!(failure.stderr, @"broker startup stalled");
                }
                StartFailureKind::Exited(_) => {
                    panic!("stalled process should time out rather than exit: {failure}")
                }
            },
            Ok(_) => panic!("stalled process must not report ready"),
        }
    }
}
