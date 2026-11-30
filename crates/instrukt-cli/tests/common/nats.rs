//! Real, disposable NATS server on a free loopback port, killed when dropped.

use std::io::Read;
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use tempfile::TempDir;

pub struct NatsServer {
    pub url: String,
    child: Child,
    _store: Option<TempDir>,
}

impl NatsServer {
    /// A server with JetStream on, its store in a temporary directory and no
    /// authentication.
    pub fn new() -> Self {
        let store = tempfile::Builder::new()
            .prefix("instrukt-nats-")
            .tempdir()
            .unwrap();
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mut server = spawn(
            &[
                "-a",
                "127.0.0.1",
                "-p",
                &port.to_string(),
                "-js",
                "-sd",
                &store.path().display().to_string(),
            ],
            port,
        );
        server._store = Some(store);
        server
    }

    /// A server started from `config`, whose client listener is `port`.
    pub fn from_config(config: &Path, port: u16) -> Self {
        spawn(&["-c", &config.display().to_string()], port)
    }

    /// The global layer's `nats` declaration naming this server as `env`'s
    /// local endpoint and `cluster`, when given, as its cluster endpoint:
    /// homes share one cluster server by naming the same one. A fresh key
    /// for the home is kept in its `secrets.env`; these servers admit any key.
    pub fn declaration(&self, env: &super::TestEnv, cluster: Option<&NatsServer>) -> String {
        let home = instrukt_core::home::Home::at_user_home(env.home().into());
        let seed = nkeys::KeyPair::new_user().seed().unwrap();
        instrukt_core::config::set_secret(&home, "INSTRUKT_NATS_SEED", &seed).unwrap();
        let cluster = cluster.map_or(String::new(), |server| {
            format!("  cluster: {{url: '{}'}}\n", server.url)
        });
        format!(
            "nats:\n  local: {{url: '{}'}}\n  seed: '${{INSTRUKT_NATS_SEED}}'\n{cluster}",
            self.url
        )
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

fn spawn(args: &[&str], port: u16) -> NatsServer {
    let mut child = Command::new(super::tool_executable("nats-server"))
        .env_clear()
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // A NATS server greets every client with its INFO line.
    super::wait_until("disposable NATS startup", Duration::from_secs(10), || {
        assert!(
            child.try_wait().unwrap().is_none(),
            "disposable NATS stopped during startup"
        );
        let mut greeting = [0; 4];
        TcpStream::connect(("127.0.0.1", port))
            .and_then(|mut stream| stream.read_exact(&mut greeting))
            .is_ok_and(|()| &greeting == b"INFO")
    });
    NatsServer {
        url: format!("nats://127.0.0.1:{port}"),
        child,
        _store: None,
    }
}
