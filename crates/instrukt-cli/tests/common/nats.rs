//! Real, disposable NATS server on a free loopback port, killed when dropped.

use std::io::{ErrorKind, Read};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use async_nats::jetstream;
use tempfile::TempDir;

pub struct NatsServer {
    pub url: String,
    child: Child,
    args: Vec<String>,
    port: u16,
    _store: Option<TempDir>,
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
        // A free port can be taken by a parallel test before this server
        // binds it: such a server stops at once, and another port is tried.
        for _ in 0..10 {
            let port = std::net::TcpListener::bind(("127.0.0.1", 0))
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            let args = vec![
                "-a".into(),
                "127.0.0.1".into(),
                "-p".into(),
                port.to_string(),
                "-js".into(),
                "-sd".into(),
                store.path().display().to_string(),
            ];
            if let Some(child) = start(&args, port) {
                return NatsServer {
                    url: format!("nats://127.0.0.1:{port}"),
                    child,
                    args,
                    port,
                    _store: Some(store),
                };
            }
        }
        panic!("disposable NATS found no free port in ten tries");
    }

    /// A server started from `config`, whose client listener is `port`.
    pub fn from_config(config: &Path, port: u16) -> Self {
        spawn(vec!["-c".into(), config.display().to_string()], port)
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
        for _ in 0..10 {
            let port = std::net::TcpListener::bind(("127.0.0.1", 0))
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            let conf_path = store.path().join("nats.conf");
            std::fs::write(
                &conf_path,
                format!(
                    "listen: \"127.0.0.1:{port}\"\njetstream {{\n  store_dir: \"{js_dir}\"\n}}\nauthorization {{\n  users: [\n{users}\n  ]\n}}\n"
                ),
            )
            .unwrap();
            let args = vec!["-c".into(), conf_path.display().to_string()];
            if let Some(child) = start(&args, port) {
                return NatsServer {
                    url: format!("nats://127.0.0.1:{port}"),
                    child,
                    args,
                    port,
                    _store: Some(store),
                };
            }
        }
        panic!("disposable authorized NATS found no free port in ten tries");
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

    /// Stops the server gracefully, its store kept for [`Self::restart`].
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
        self.child = start(&self.args, self.port).expect("disposable NATS restarted");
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
        let config = rustls::ServerConfig::builder()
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

fn spawn(args: Vec<String>, port: u16) -> NatsServer {
    NatsServer {
        url: format!("nats://127.0.0.1:{port}"),
        child: start(&args, port).expect("disposable NATS started"),
        args,
        port,
        _store: None,
    }
}

/// Starts a server with `args` and waits for it to greet on `port`; `None`
/// when it stopped during startup.
fn start(args: &[String], port: u16) -> Option<Child> {
    let mut child = Command::new(super::tool_executable("nats-server"))
        .env_clear()
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // A NATS server greets every client with its INFO line.
    let mut stopped = false;
    super::wait_until("disposable NATS startup", Duration::from_secs(10), || {
        stopped = child.try_wait().unwrap().is_some();
        let mut greeting = [0; 4];
        stopped
            || TcpStream::connect(("127.0.0.1", port))
                .and_then(|mut stream| stream.read_exact(&mut greeting))
                .is_ok_and(|()| &greeting == b"INFO")
    });
    (!stopped).then_some(child)
}
