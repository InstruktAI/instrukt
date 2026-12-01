//! Real, disposable NATS server on a free loopback port, killed when dropped.

use std::io::Read;
use std::net::TcpStream;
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
    instrukt_runner::transport::NatsClient::connect_local(&instrukt_core::config::NatsSettings {
        local: url.to_owned(),
        cluster: None,
        seed: nkeys::KeyPair::new_user().seed().unwrap(),
    })
    .unwrap()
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
