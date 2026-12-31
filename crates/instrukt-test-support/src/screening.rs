//! A stand-in for the model that judges untrusted text: a loopback server
//! that gives every screening call the answer the test set.
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use serde_json::{Value, json};

type Failure = Box<dyn std::error::Error>;

/// What the next calls are answered.
#[derive(Clone, Debug)]
pub enum Verdict {
    Benign,
    /// Unsafe, with the reason the model gives.
    Flagged(String),
    /// `503`, to be asked again.
    Unavailable,
    /// The first endpoint finds the call too large, every other one refuses
    /// the credentials.
    Misconfigured,
}

struct Shared {
    verdict: Verdict,
    calls: usize,
}

pub struct ScreeningStub {
    port: u16,
    server: Arc<tiny_http::Server>,
    shared: Arc<Mutex<Shared>>,
    serving: Option<JoinHandle<()>>,
}

impl ScreeningStub {
    pub fn start(verdict: Verdict) -> Result<Self, Failure> {
        let server =
            Arc::new(tiny_http::Server::http("127.0.0.1:0").map_err(|error| error.to_string())?);
        let port = server
            .server_addr()
            .to_ip()
            .ok_or("the screening stub has no address")?
            .port();
        let shared = Arc::new(Mutex::new(Shared { verdict, calls: 0 }));
        let serving = std::thread::spawn({
            let (server, shared) = (Arc::clone(&server), Arc::clone(&shared));
            move || {
                for mut call in server.incoming_requests() {
                    let verdict = {
                        let mut shared = shared.lock().unwrap_or_else(PoisonError::into_inner);
                        shared.calls += 1;
                        shared.verdict.clone()
                    };
                    // A caller that is gone needs neither its text read nor
                    // an answer.
                    if call.as_reader().read_to_end(&mut Vec::new()).is_ok() {
                        let primary = call.url().starts_with("/primary/");
                        drop(call.respond(answer(&verdict, primary)));
                    }
                }
            }
        });
        Ok(Self {
            port,
            server,
            shared,
            serving: Some(serving),
        })
    }

    pub fn answer(&self, verdict: Verdict) {
        self.lock().verdict = verdict;
    }

    /// How many calls arrived.
    pub fn calls(&self) -> usize {
        self.lock().calls
    }

    /// Screens the computer of `instrukt_home` through the endpoints at
    /// `paths` of this stand-in, in that order.
    pub fn configure(&self, instrukt_home: &Path, paths: &[&str]) -> Result<(), Failure> {
        let file = instrukt_home.join("instrukt.yaml");
        let mut layer: serde_yaml_ng::Value = serde_yaml_ng::from_slice(&std::fs::read(&file)?)?;
        let endpoints: Vec<Value> = paths
            .iter()
            .map(|path| {
                json!({
                    "url": format!("http://127.0.0.1:{}/{path}", self.port),
                    "model": "test-screener",
                })
            })
            .collect();
        layer["llm"] = serde_yaml_ng::to_value(json!({ "screening": endpoints }))?;
        instrukt_core::fsx::write(&file, serde_yaml_ng::to_string(&layer)?)?;
        Ok(())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn answer(verdict: &Verdict, primary: bool) -> tiny_http::ResponseBox {
    let judged = |content: Value| {
        tiny_http::Response::from_string(
            json!({"choices": [{
                "finish_reason": "stop",
                "message": {"content": content.to_string()},
            }]})
            .to_string(),
        )
        .boxed()
    };
    let refused = |status: u16| tiny_http::Response::empty(status).boxed();
    match verdict {
        Verdict::Benign => judged(json!({"verdict": "benign"})),
        Verdict::Flagged(reason) => judged(json!({"verdict": "flagged", "reason": reason})),
        Verdict::Unavailable => refused(503),
        Verdict::Misconfigured if primary => refused(413),
        Verdict::Misconfigured => refused(401),
    }
}

impl Drop for ScreeningStub {
    fn drop(&mut self) {
        self.server.unblock();
        if let Some(serving) = self.serving.take() {
            drop(serving.join());
        }
    }
}
