//! A loopback proxy in front of a disposable NATS server that can alter what
//! clients send it: turn their acknowledgements into requests to deliver the
//! message again, or send their publications on a subject nowhere, so a test
//! drives a lost acknowledgement or a refused publication without waiting.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use super::nats::NatsServer;

/// What the proxy does to what clients send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rule {
    /// Everything passes unchanged.
    Pass,
    /// The next positive acknowledgement for the named durable reader asks for
    /// the message again instead; later ones pass.
    NakNextAckFor(String),
    /// Every publication on a subject starting with this prefix goes to a
    /// subject no stream holds, so it is refused.
    Refuse(String),
}

pub struct NatsGate {
    pub url: String,
    rule: Arc<Mutex<Rule>>,
}

impl NatsGate {
    /// A proxy forwarding each connection to `server`, passing everything.
    pub fn new(server: &NatsServer) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("nats://{}", listener.local_addr().unwrap());
        let upstream = server.url.strip_prefix("nats://").unwrap().to_owned();
        let rule = Arc::new(Mutex::new(Rule::Pass));
        let shared = Arc::clone(&rule);
        std::thread::spawn(move || {
            for client in listener.incoming() {
                let Ok(client) = client else { return };
                let Ok(server) = TcpStream::connect(&upstream) else {
                    continue;
                };
                let rule = Arc::clone(&shared);
                let (mut from_server, mut to_client) =
                    (server.try_clone().unwrap(), client.try_clone().unwrap());
                std::thread::spawn(move || std::io::copy(&mut from_server, &mut to_client));
                std::thread::spawn(move || forward(client, server, &rule));
            }
        });
        Self { url, rule }
    }

    pub fn set(&self, rule: Rule) {
        *rule_lock(&self.rule) = rule;
    }
}

/// Copies what a client sends to the server, applying the rule to each
/// publication.
fn forward(client: TcpStream, mut server: TcpStream, rule: &Mutex<Rule>) {
    let mut client = BufReader::new(client);
    let mut line = String::new();
    loop {
        line.clear();
        if client.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        let (headers, size) = match words.first().copied() {
            // HPUB carries its headers inside the counted bytes.
            Some("PUB") => (
                false,
                words.last().and_then(|size| size.parse::<usize>().ok()),
            ),
            Some("HPUB") => (
                true,
                words.last().and_then(|size| size.parse::<usize>().ok()),
            ),
            _ => (false, None),
        };
        let Some(size) = size else {
            if server.write_all(line.as_bytes()).is_err() {
                return;
            }
            continue;
        };
        let mut payload = vec![0; size + 2];
        if client.read_exact(&mut payload).is_err() {
            return;
        }
        payload.truncate(size);
        let mut subject = words[1].to_owned();
        let current = rule_lock(rule).clone();
        match current {
            Rule::NakNextAckFor(reader)
                if !headers
                    && subject.starts_with("$JS.ACK.")
                    && subject.split('.').any(|segment| segment == reader)
                    && payload == b"+ACK" =>
            {
                payload = b"-NAK".to_vec();
                *rule_lock(rule) = Rule::Pass;
            }
            Rule::Refuse(prefix) if subject.starts_with(&prefix) => {
                subject = format!("refused.{subject}");
            }
            _ => {}
        }
        let mut rewritten: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
        rewritten[1] = subject;
        // The last word is the size of everything that follows, headers
        // included; only a payload without headers is ever rewritten.
        let last = rewritten.len() - 1;
        rewritten[last] = payload.len().to_string();
        let mut out = rewritten.join(" ").into_bytes();
        out.extend_from_slice(b"\r\n");
        out.extend_from_slice(&payload);
        out.extend_from_slice(b"\r\n");
        if server.write_all(&out).is_err() {
            return;
        }
    }
}

fn rule_lock(rule: &Mutex<Rule>) -> std::sync::MutexGuard<'_, Rule> {
    rule.lock().unwrap()
}
