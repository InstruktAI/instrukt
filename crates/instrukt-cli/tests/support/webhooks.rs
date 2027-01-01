//! Real HTTP receiver, isolated project declarations and a disposable NATS
//! server.
#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::panic,
    reason = "shared test setup"
)]
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Stdio};
use std::time::Duration;

use hmac::{Hmac, KeyInit, Mac};
use instrukt_core::config::Configuration;
use instrukt_core::home::Home;
use instrukt_core::machine::machine_id;
use instrukt_runner::events::EventEnvelope;
use instrukt_runner::state::RunnerState;
use instrukt_runner::transport::{EventScope, EventTransport};
use instrukt_runner::webhooks::{Pass, WebhookIntake};
use sha2::Sha256;

use crate::common::nats::NatsServer;
use crate::fixtures::event_transport::Computer;

pub const SECRET: &str = "declaring-project-key";
pub const OLD: &str = "previous-project-key";

pub struct Receiver {
    child: Child,
    port: u16,
}

impl Receiver {
    pub fn start(computer: &Computer, cluster: &NatsServer) -> Self {
        computer.config(cluster, None);
        computer.tick();
        let machine = computer.computer();
        let global = computer.env.instrukt_home().join("instrukt.yaml");
        let base = std::fs::read_to_string(&global).unwrap();
        for _ in 0..10 {
            // Keep the reservation through setup, then wait for this child's own
            // bind completion. A random connection can belong to another test.
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            std::fs::write(
                &global,
                format!("{base}ingress: {{computer: '{machine}', port: {port}}}\n"),
            )
            .unwrap();
            drop(listener);
            match Self::spawn(computer, port) {
                Ok(receiver) => return receiver,
                Err(detail) if detail.contains("Address already in use") => continue,
                Err(detail) => panic!("receiver did not start: {detail}"),
            }
        }
        panic!("could not reserve a loopback port after ten bind collisions");
    }

    pub fn start_with_url(computer: &Computer, cluster: &NatsServer) -> Self {
        computer.config(cluster, None);
        computer.tick();
        let machine = computer.computer();
        Self::start_for_env(&computer.env, &machine, true)
    }

    pub fn start_with_https_url(computer: &Computer, cluster: &NatsServer) -> Self {
        computer.config(cluster, None);
        computer.tick();
        let machine = computer.computer();
        let global = computer.env.instrukt_home().join("instrukt.yaml");
        let base = std::fs::read_to_string(&global).unwrap();
        for _ in 0..10 {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            std::fs::write(
                &global,
                format!(
                    "{base}ingress: {{computer: '{machine}', port: {port}, url: 'https://hooks.example.test'}}\n"
                ),
            )
            .unwrap();
            drop(listener);
            match Self::spawn(computer, port) {
                Ok(receiver) => return receiver,
                Err(detail) if detail.contains("Address already in use") => continue,
                Err(detail) => panic!("receiver did not start: {detail}"),
            }
        }
        panic!("could not reserve a loopback port after ten bind collisions");
    }

    pub fn start_for_env(env: &crate::common::TestEnv, machine: &str, set_url: bool) -> Self {
        let global = env.instrukt_home().join("instrukt.yaml");
        let base = std::fs::read_to_string(&global).unwrap();
        for _ in 0..10 {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let ingress_line = if set_url {
                format!(
                    "ingress: {{computer: '{machine}', port: {port}, url: 'http://127.0.0.1:{port}'}}\n"
                )
            } else {
                format!("ingress: {{computer: '{machine}', port: {port}}}\n")
            };
            std::fs::write(&global, format!("{base}{ingress_line}")).unwrap();
            drop(listener);
            match Self::spawn_env(env, port) {
                Ok(receiver) => return receiver,
                Err(detail) if detail.contains("Address already in use") => continue,
                Err(detail) => panic!("receiver did not start: {detail}"),
            }
        }
        panic!("could not reserve a loopback port after ten bind collisions");
    }

    pub fn start_sign_in_only_ingress(
        env: &crate::common::TestEnv,
        machine: &str,
        reactions: &str,
    ) -> Self {
        let global = env.instrukt_home().join("instrukt.yaml");
        let base = std::fs::read_to_string(&global).unwrap();
        for _ in 0..10 {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let ingress_line = format!(
                "ingress: {{computer: '{machine}', reactions: '{reactions}', port: {port}, url: 'http://127.0.0.1:{port}'}}\n"
            );
            std::fs::write(&global, format!("{base}{ingress_line}")).unwrap();
            drop(listener);
            match Self::spawn_env(env, port) {
                Ok(receiver) => return receiver,
                Err(detail) if detail.contains("Address already in use") => continue,
                Err(detail) => panic!("receiver did not start: {detail}"),
            }
        }
        panic!("could not reserve a loopback port after ten bind collisions");
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn spawn(computer: &Computer, port: u16) -> Result<Self, String> {
        Self::spawn_env(&computer.env, port)
    }

    pub fn spawn_for_env(env: &crate::common::TestEnv, port: u16) -> Result<Self, String> {
        Self::spawn_env(env, port)
    }

    fn spawn_env(env: &crate::common::TestEnv, port: u16) -> Result<Self, String> {
        let log = env.log_dir().join("webhooks.log");
        let offset = match std::fs::metadata(&log) {
            Ok(metadata) => metadata.len(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
            Err(error) => return Err(error.to_string()),
        };
        let child = env
            .instrukt_process(&env.path(""))
            .args(["webhooks", "serve"])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut receiver = Self { child, port };
        let mut outcome = None;
        crate::common::wait_until(
            "webhook receiver readiness",
            Duration::from_secs(15),
            || {
                if let Some(status) = receiver.child.try_wait().unwrap() {
                    assert!(
                        !status.success(),
                        "receiver exited successfully before listening"
                    );
                    let mut error = String::new();
                    receiver
                        .child
                        .stderr
                        .take()
                        .unwrap()
                        .read_to_string(&mut error)
                        .unwrap();
                    outcome = Some(Err(error));
                    return true;
                }
                match std::fs::File::open(&log) {
                    Ok(mut file) => {
                        file.seek(SeekFrom::Start(offset)).unwrap();
                        let mut startup = String::new();
                        file.read_to_string(&mut startup).unwrap();
                        // Only this spawn's new records synchronize readiness.
                        // The tests assert real HTTP/NATS outcomes, never logs.
                        if startup.contains("event=webhooks_listening") {
                            outcome = Some(Ok(()));
                            return true;
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        outcome = Some(Err(error.to_string()));
                        return true;
                    }
                }
                false
            },
        );
        outcome.unwrap()?;
        Ok(receiver)
    }

    pub fn request(
        &self,
        method: &str,
        route: &str,
        body: &[u8],
        headers: &[(&str, &str)],
    ) -> (u16, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        write!(stream, "{method} {route} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: {}\r\n", body.len()).unwrap();
        for (name, value) in headers {
            write!(stream, "{name}: {value}\r\n").unwrap();
        }
        stream.write_all(b"\r\n").unwrap();
        stream.write_all(body).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        let (head, body) = response.split_once("\r\n\r\n").unwrap();
        (
            head.split_whitespace().nth(1).unwrap().parse().unwrap(),
            body.into(),
        )
    }

    pub fn signed(
        &self,
        route: &str,
        body: &[u8],
        secret: &str,
        extra: &[(&str, &str)],
    ) -> (u16, String) {
        let signature = signature(body, secret);
        let header = if route.ends_with("/github") {
            "X-Hub-Signature-256"
        } else {
            "X-Hook-Signature"
        };
        let mut headers = vec![(header, signature.as_str())];
        headers.extend_from_slice(extra);
        self.request("POST", route, body, &headers)
    }

    /// Sends a delivery, which gets the one answer every address of the right
    /// form gets.
    pub fn stores(&self, route: &str, body: &[u8], headers: &[(&str, &str)]) {
        assert_eq!(
            self.request("POST", route, body, headers),
            (202, "stored\n".to_owned()),
            "{route}"
        );
    }

    /// As [`Self::stores`], signed with `secret`.
    pub fn stores_signed(&self, route: &str, body: &[u8], secret: &str) {
        assert_eq!(
            self.signed(route, body, secret, &[]),
            (202, "stored\n".to_owned()),
            "{route}"
        );
    }

    pub fn restart_refusal(&self, computer: &Computer) -> String {
        match Self::spawn(computer, self.port) {
            Ok(_) => panic!("receiver unexpectedly restarted"),
            Err(error) => error,
        }
    }

    pub fn exited(&mut self) -> bool {
        self.child.try_wait().unwrap().is_some()
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        if self.child.try_wait().unwrap().is_none() {
            self.child.kill().unwrap();
        }
        self.child.wait().unwrap();
    }
}

pub fn signature(body: &[u8], secret: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(body);
    format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
}

pub fn declare(computer: &Computer, declaration: &str) {
    computer.project.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {}\nproject: fork\nmodules: {{todos: false}}\nwebhooks: {declaration}\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    );
    for (name, value) in [("HOOK_KEY", SECRET), ("OLD_KEY", OLD)] {
        computer
            .env
            .instrukt(computer.project.path())
            .args(["secrets", "set", name])
            .write_stdin(value)
            .assert()
            .success();
    }
}

/// Makes `reacting` the computer that reacts to what `ingress`, whose receiver
/// runs, takes in through `cluster`; the ingress then chooses no runtime.
pub fn split(ingress: &Computer, reacting: &Computer, cluster: &NatsServer) {
    reacting.config(cluster, None);
    let home = Home::at_user_home(reacting.env.home().to_path_buf());
    let reacts = machine_id(&home).unwrap();
    let here = ingress.computer();
    let global = ingress.env.instrukt_home().join("instrukt.yaml");
    let settings: String = std::fs::read_to_string(&global)
        .unwrap()
        .replace(
            &format!("computer: '{here}',"),
            &format!("computer: '{here}', reactions: '{reacts}',"),
        )
        .lines()
        .filter(|line| !line.starts_with("runner:"))
        .map(|line| format!("{line}\n"))
        .collect();
    let agreed = settings
        .lines()
        .find(|line| line.starts_with("ingress:"))
        .unwrap();
    let other = reacting.env.instrukt_home().join("instrukt.yaml");
    let text = std::fs::read_to_string(&other).unwrap();
    std::fs::write(&other, format!("{text}{agreed}\n")).unwrap();
    std::fs::write(&global, settings).unwrap();
}

/// Has the computer of `env` judge the deliveries stored for it, as its runner
/// does on every wake, without the rest of a wake.
pub fn react(env: &crate::common::TestEnv) {
    react_within(env, None);
}

/// As [`react`], waiting up to `patience` for a delivery to be offered.
pub fn react_within(env: &crate::common::TestEnv, patience: Option<Duration>) {
    let home = Home::at_user_home(env.home().to_path_buf());
    let transport =
        EventTransport::from_config(&Configuration::load_global(&home).unwrap()).unwrap();
    let computer = machine_id(&home).unwrap();
    let intake = WebhookIntake::new(
        RunnerState::new(&home),
        std::sync::Arc::new(transport),
        computer.as_str(),
    );
    assert_eq!(intake.pass(patience).unwrap(), Pass::Done);
}

/// What `computer` refused: `<address> <reason> <count>` each, sorted.
pub fn refusals(computer: &Computer) -> Vec<String> {
    let db = computer.db();
    let mut rows = db
        .prepare("SELECT address || ' ' || reason || ' ' || count FROM webhook_refusals ORDER BY 1")
        .unwrap();
    let refused = rows.query_map([], |row| row.get(0)).unwrap();
    refused.collect::<Result<_, _>>().unwrap()
}

/// What `instrukt events status` of `computer` shows.
pub fn status(computer: &Computer) -> serde_json::Value {
    let shown = computer
        .env
        .run(&computer.env.path(""), ["events", "status", "--json"])
        .success();
    serde_json::from_slice(&shown.get_output().stdout).unwrap()
}

/// How many deliveries wait on `server`.
pub fn waiting(server: &NatsServer) -> usize {
    server.messages("INSTRUKT_INBOUND").len()
}

/// The events the cluster stream on `server` holds, oldest first.
pub fn events(server: &NatsServer) -> Vec<EventEnvelope> {
    server
        .messages(EventScope::Cluster.stream())
        .iter()
        .map(|message| EventEnvelope::decode(std::str::from_utf8(message).unwrap()).unwrap())
        .collect()
}

pub const NATIVE: &str = "/hooks/inbound/project/fork/erp";
pub const GITHUB: &str = "/hooks/inbound/project/fork/github";
pub const BODY: &[u8] = br#"{"name":"invoice.paid","payload":{"invoice":42}}"#;
