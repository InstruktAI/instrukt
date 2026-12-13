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
const POLL_INTERVAL: Duration = Duration::from_millis(10);
const STDERR_CAPTURE_LIMIT: usize = 8 * 1024;
const EPHEMERAL_START_ATTEMPTS: usize = 3;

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
        // Let nats-server bind an OS-assigned loopback port (-p -1) and report
        // it via --ports_file_dir so no dropped probe listener creates a
        // port-reservation TOCTOU race with parallel fixtures.
        let base_args = vec![
            "-a".into(),
            "127.0.0.1".into(),
            "-js".into(),
            "-sd".into(),
            store.path().display().to_string(),
        ];
        let mut launch_args = base_args.clone();
        launch_args.push("-p".into());
        launch_args.push("-1".into());
        let (child, port) = start_ephemeral(&launch_args)
            .unwrap_or_else(|failure| panic!("disposable NATS failed to start: {failure}"));
        let mut restart_args = base_args;
        restart_args.push("-p".into());
        restart_args.push(port.to_string());
        NatsServer {
            url: format!("nats://127.0.0.1:{port}"),
            child,
            args: restart_args,
            port,
            _store: Some(store),
        }
    }

    /// A server started from `config`, whose client listener is `port`.
    pub fn from_config(config: &Path, port: u16) -> Self {
        let args = vec!["-c".into(), config.display().to_string()];
        let child = start_fixed(&args, port).unwrap_or_else(|failure| {
            panic!(
                "disposable NATS from {} failed to start: {failure}",
                config.display()
            )
        });
        NatsServer {
            url: format!("nats://127.0.0.1:{port}"),
            child,
            args,
            port,
            _store: None,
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
        let conf_path = store.path().join("nats.conf");
        std::fs::write(
            &conf_path,
            format!(
                "host: \"127.0.0.1\"\nport: -1\njetstream {{\n  store_dir: \"{js_dir}\"\n}}\nauthorization {{\n  users: [\n{users}\n  ]\n}}\n"
            ),
        )
        .unwrap();
        let launch_args = vec!["-c".into(), conf_path.display().to_string()];
        let (child, port) = start_ephemeral(&launch_args).unwrap_or_else(|failure| {
            panic!("disposable authorized NATS failed to start: {failure}")
        });
        let restart_args = vec![
            "-c".into(),
            conf_path.display().to_string(),
            "-p".into(),
            port.to_string(),
        ];
        NatsServer {
            url: format!("nats://127.0.0.1:{port}"),
            child,
            args: restart_args,
            port,
            _store: Some(store),
        }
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
        self.child = start_fixed(&self.args, self.port)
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

enum PortDiscovery<'a> {
    Fixed(u16),
    PortsFileDir(&'a Path),
}

struct StartFailure {
    pid: u32,
    exit_status: Option<ExitStatus>,
    port: Option<u16>,
    last_probe_error: Option<String>,
    stderr: String,
}

impl fmt::Display for StartFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.exit_status {
            Some(status) => write!(f, "pid {} exited during startup ({status})", self.pid)?,
            None => write!(f, "pid {} timed out waiting for startup", self.pid)?,
        }
        if let Some(port) = self.port {
            write!(f, " on 127.0.0.1:{port}")?;
        }
        if let Some(probe_error) = &self.last_probe_error {
            write!(f, "; last probe: {probe_error}")?;
        }
        if !self.stderr.is_empty() {
            write!(f, "; stderr: {}", self.stderr)?;
        }
        Ok(())
    }
}

enum StartOutcome {
    Ready { child: Child, port: u16 },
    Exited(StartFailure),
    TimedOut(StartFailure),
}

fn start_ephemeral(launch_args: &[String]) -> Result<(Child, u16), StartFailure> {
    let program = super::tool_executable("nats-server");
    let mut last_failure = None;
    for _ in 0..EPHEMERAL_START_ATTEMPTS {
        let ports_dir = tempfile::Builder::new()
            .prefix("instrukt-nats-ports-")
            .tempdir()
            .unwrap();
        let mut args = launch_args.to_vec();
        args.push("--ports_file_dir".into());
        args.push(ports_dir.path().display().to_string());
        match start_process(
            &program,
            &args,
            PortDiscovery::PortsFileDir(ports_dir.path()),
            STARTUP_TIMEOUT,
            PROBE_TIMEOUT,
        ) {
            StartOutcome::Ready { child, port } => return Ok((child, port)),
            StartOutcome::Exited(failure) => last_failure = Some(failure),
            StartOutcome::TimedOut(failure) => return Err(failure),
        }
    }
    Err(last_failure.expect("ephemeral start attempts is non-zero"))
}

fn start_fixed(args: &[String], port: u16) -> Result<Child, StartFailure> {
    let program = super::tool_executable("nats-server");
    match start_process(
        &program,
        args,
        PortDiscovery::Fixed(port),
        STARTUP_TIMEOUT,
        PROBE_TIMEOUT,
    ) {
        StartOutcome::Ready { child, .. } => Ok(child),
        StartOutcome::Exited(failure) | StartOutcome::TimedOut(failure) => Err(failure),
    }
}

/// Starts `program` with `args` and waits for it to greet with NATS `INFO` on
/// either a fixed port or the loopback port published in `--ports_file_dir`.
/// Every socket probe is bounded by `probe_timeout` (capped by remaining
/// `startup_timeout`), `try_wait()` runs before and after failed probes so an
/// exited child is never masked by a silent peer, and a timed-out child is
/// killed and reaped before returning its captured stderr.
fn start_process(
    program: &Path,
    args: &[String],
    discovery: PortDiscovery<'_>,
    startup_timeout: Duration,
    probe_timeout: Duration,
) -> StartOutcome {
    let mut stderr_capture = tempfile::tempfile().unwrap();
    let child_stderr = stderr_capture.try_clone().unwrap();
    let mut child = Command::new(program)
        .env_clear()
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::from(child_stderr))
        .spawn()
        .unwrap();
    let pid = child.id();
    let deadline = Instant::now() + startup_timeout;
    let mut resolved_port = match discovery {
        PortDiscovery::Fixed(port) => Some(port),
        PortDiscovery::PortsFileDir(_) => None,
    };
    let mut last_probe_error: Option<String> = None;

    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return StartOutcome::Exited(StartFailure {
                pid,
                exit_status: Some(status),
                port: resolved_port,
                last_probe_error,
                stderr: read_captured_stderr(&mut stderr_capture),
            });
        }

        if resolved_port.is_none()
            && let PortDiscovery::PortsFileDir(dir) = discovery
        {
            resolved_port = read_ports_file(dir, pid);
            if resolved_port.is_none() {
                last_probe_error = Some("waiting for nats-server ports file".to_owned());
            }
        }

        if let Some(port) = resolved_port {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if !remaining.is_zero() {
                match probe_nats_greeting(port, probe_timeout.min(remaining)) {
                    Ok(()) => {
                        if let Some(status) = child.try_wait().unwrap() {
                            return StartOutcome::Exited(StartFailure {
                                pid,
                                exit_status: Some(status),
                                port: Some(port),
                                last_probe_error: Some(
                                    "peer greeted on target port, but child exited".to_owned(),
                                ),
                                stderr: read_captured_stderr(&mut stderr_capture),
                            });
                        }
                        return StartOutcome::Ready { child, port };
                    }
                    Err(err) => {
                        last_probe_error = Some(err.to_string());
                        if let Some(status) = child.try_wait().unwrap() {
                            return StartOutcome::Exited(StartFailure {
                                pid,
                                exit_status: Some(status),
                                port: Some(port),
                                last_probe_error,
                                stderr: read_captured_stderr(&mut stderr_capture),
                            });
                        }
                    }
                }
            }
        }

        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            if let Some(status) = child.try_wait().unwrap() {
                return StartOutcome::Exited(StartFailure {
                    pid,
                    exit_status: Some(status),
                    port: resolved_port,
                    last_probe_error,
                    stderr: read_captured_stderr(&mut stderr_capture),
                });
            }
            kill_and_reap(&mut child);
            return StartOutcome::TimedOut(StartFailure {
                pid,
                exit_status: None,
                port: resolved_port,
                last_probe_error,
                stderr: read_captured_stderr(&mut stderr_capture),
            });
        }
        std::thread::sleep(POLL_INTERVAL.min(remaining));
    }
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

fn read_ports_file(dir: &Path, pid: u32) -> Option<u16> {
    let suffix = format!("_{pid}.ports");
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().ends_with(&suffix) {
            let contents = std::fs::read_to_string(entry.path()).ok()?;
            if let Some(port) = parse_ports_file(&contents) {
                return Some(port);
            }
        }
    }
    None
}

fn parse_ports_file(contents: &str) -> Option<u16> {
    let parsed: serde_json::Value = serde_json::from_str(contents).ok()?;
    let urls = parsed.get("nats")?.as_array()?;
    urls.iter()
        .filter_map(serde_json::Value::as_str)
        .find_map(|url| {
            let authority = url.strip_prefix("nats://")?;
            let (host, port) = authority.rsplit_once(':')?;
            (host == "127.0.0.1")
                .then(|| port.parse::<u16>().ok())
                .flatten()
        })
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
    use super::{NatsServer, PortDiscovery, StartOutcome, client, client_with_seed, start_process};
    use crate::common::tool_executable;
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn fixed_port_startup_detects_child_exit_behind_a_silent_accepting_peer() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let dir = tempfile::Builder::new()
            .prefix("instrukt-nats-silent-peer-")
            .tempdir()
            .unwrap();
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
            "until [ -e \"$1\" ]; do :; done; echo 'address already in use' >&2; exit 1".into(),
            "sh".into(),
            accepted_marker.display().to_string(),
        ];
        let outcome = start_process(
            &tool_executable("sh"),
            &args,
            PortDiscovery::Fixed(port),
            Duration::from_secs(2),
            Duration::from_millis(100),
        );

        release_tx.send(()).unwrap();
        peer.join().unwrap();

        match outcome {
            StartOutcome::Exited(failure) => {
                assert_eq!(
                    failure.exit_status.and_then(|status| status.code()),
                    Some(1)
                );
                assert_eq!(failure.port, Some(port));
                insta::assert_snapshot!(failure.stderr, @"address already in use");
            }
            StartOutcome::Ready { .. } => {
                panic!("silent peer must not satisfy NATS INFO greeting")
            }
            StartOutcome::TimedOut(failure) => {
                panic!("silent peer masked child exit until timeout: {failure}")
            }
        }
    }

    #[test]
    fn timed_out_startup_kills_and_reaps_the_child_with_captured_stderr() {
        let dir = tempfile::Builder::new()
            .prefix("instrukt-nats-timeout-")
            .tempdir()
            .unwrap();
        let args = vec![
            "-c".into(),
            "echo 'broker startup stalled' >&2; exec \"$1\" 30".into(),
            "sh".into(),
            tool_executable("sleep").display().to_string(),
        ];

        let outcome = start_process(
            &tool_executable("sh"),
            &args,
            PortDiscovery::PortsFileDir(dir.path()),
            Duration::from_millis(400),
            Duration::from_millis(50),
        );

        match outcome {
            StartOutcome::TimedOut(failure) => {
                assert_eq!(failure.exit_status, None);
                assert_eq!(failure.port, None);
                // Signal 0 returns ESRCH only after the process is both dead and reaped.
                let pid = nix::unistd::Pid::from_raw(i32::try_from(failure.pid).unwrap());
                assert_eq!(
                    nix::sys::signal::kill(pid, None),
                    Err(nix::errno::Errno::ESRCH)
                );
                insta::assert_snapshot!(failure.stderr, @"broker startup stalled");
            }
            StartOutcome::Ready { .. } => panic!("stalled process must not report ready"),
            StartOutcome::Exited(failure) => {
                panic!("stalled process should time out rather than exit: {failure}")
            }
        }
    }

    #[test]
    fn ephemeral_nats_starts_via_ports_file_and_restarts_on_the_same_port() {
        let mut plain = NatsServer::new();
        let plain_port = plain.port();
        assert_ne!(plain_port, 0);
        client(&plain.url).health().unwrap();
        plain.stop();
        plain.restart();
        assert_eq!(plain.port(), plain_port);
        client(&plain.url).health().unwrap();

        let key = nkeys::KeyPair::new_user();
        let public = key.public_key();
        let seed = key.seed().unwrap();
        let mut auth = NatsServer::with_authorized_keys(&[&public]);
        let auth_port = auth.port();
        assert_ne!(auth_port, 0);
        client_with_seed(&auth.url, &seed).health().unwrap();
        auth.stop();
        auth.restart();
        assert_eq!(auth.port(), auth_port);
        client_with_seed(&auth.url, &seed).health().unwrap();
    }
}
