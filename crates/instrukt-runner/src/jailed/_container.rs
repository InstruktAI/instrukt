//! Per-procedure networkless Docker container driver and framed stdio bridge
//! to the pinned Pi SDK entrypoint (`jailed-pi-entry.mjs`).
//!
//! Security boundary:
//! - One container per `(company, procedure)` with `--network none`,
//!   `--read-only`, `--tmpfs /tmp:rw,noexec,nosuid,size=64m`, `--cap-drop ALL`,
//!   `--security-opt no-new-privileges`, `--pids-limit 128`, `--memory 512m`,
//!   and zero host mounts.
//! - Zero raw provider API keys ever enter the container.
//! - Each turn attempt runs `docker exec -i <container> node /app/jailed-pi-entry.mjs`,
//!   forwarding `http_request` frames to the guest Provider Gateway and
//!   `tool_call` frames to the guest Command Proxy.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use base64::Engine as _;
use instrukt_core::config::{JailedProviderCandidate, SecretValue};
use instrukt_core::ids::{ProjectSlug, SnippetId};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::_gateway::{GatewayFailureKind, GatewayRequest, forward_request};
use super::_proxy::{ProxyCallRequest, ProxyCallResponse};

/// Structured history item hydrated into Pi's in-memory session on every attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub role: String,
    pub content: String,
    pub timestamp: i64,
}

/// Request handed to a container driver to execute one provider attempt.
pub struct AttemptSpec<'a> {
    pub company: &'a ProjectSlug,
    pub procedure_id: &'a SnippetId,
    pub image: &'a str,
    pub candidate: &'a JailedProviderCandidate,
    pub api_key: &'a SecretValue,
    pub system_prompt: &'a str,
    pub tool_description: &'a str,
    pub history: &'a [HistoryEntry],
    pub input: &'a str,
}

/// Result of one provider attempt inside the procedure's jail container.
#[derive(Debug, Clone)]
pub struct AttemptResult {
    pub container_id: String,
    pub reply_text: String,
    pub streamed_any_text: bool,
}

/// Failure returned by one provider attempt.
#[derive(Debug, Clone)]
pub struct AttemptFailure {
    pub kind: GatewayFailureKind,
    pub summary: String,
    pub streamed_any_text: bool,
}

/// Callbacks supplied by the guest turn coordinator for tool calls and live
/// assistant text deltas during an attempt.
pub trait AttemptCallbacks {
    fn on_tool_call(&mut self, req: ProxyCallRequest) -> ProxyCallResponse;
    fn on_text_delta(&mut self, delta: &str);
}

/// Abstraction over container execution (real Docker in production; injectable
/// only where tests do not need a Docker daemon).
pub trait ContainerDriver: Send + Sync {
    fn run_attempt(
        &self,
        spec: &AttemptSpec<'_>,
        callbacks: &mut dyn AttemptCallbacks,
    ) -> Result<AttemptResult, AttemptFailure>;
}

/// Deterministic Docker container name for one `(company, procedure)` pair so
/// multiple visitors routed to the same jailed procedure reuse one container.
pub fn container_name(company: &ProjectSlug, procedure_id: &SnippetId) -> String {
    let mut hasher = Sha256::new();
    hasher.update(company.as_str().as_bytes());
    hasher.update(b":");
    hasher.update(procedure_id.as_str().as_bytes());
    let digest = hex::encode(hasher.finalize());
    format!("instrukt-jail-{}", &digest[..16])
}

/// Production Docker container driver running Pi in a networkless, read-only,
/// capability-dropped container per `(company, procedure)`.
#[derive(Debug, Clone, Default)]
pub struct DockerContainerDriver {
    /// Optional prefix for container names (isolates tests cleanly without touching prod names).
    pub name_prefix: Option<String>,
}

impl DockerContainerDriver {
    pub fn container_name_for(&self, company: &ProjectSlug, procedure_id: &SnippetId) -> String {
        let base = container_name(company, procedure_id);
        match &self.name_prefix {
            Some(prefix) => format!("{prefix}-{base}"),
            None => base,
        }
    }

    /// Ensures the single per-procedure container exists and is running,
    /// returning its Docker container ID. Recreates transparently if removed.
    pub fn ensure_container_running(
        &self,
        company: &ProjectSlug,
        procedure_id: &SnippetId,
        image: &str,
    ) -> Result<String, String> {
        let name = self.container_name_for(company, procedure_id);
        if let Some((id, running)) = inspect_container(&name)? {
            if running {
                return Ok(id);
            }
            let status = Command::new("docker")
                .args(["start", &name])
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .output()
                .map_err(|e| format!("failed to start jail container `{name}`: {e}"))?;
            if status.status.success() {
                return Ok(id);
            }
            // Fall through to recreate if the stopped container could not start.
            let _ = Command::new("docker")
                .args(["rm", "-f", &name])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }

        let run_args = docker_run_args(&name, company, procedure_id, image);
        let output = Command::new("docker")
            .args(&run_args)
            .output()
            .map_err(|e| format!("failed to launch jail container `{name}`: {e}"))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!(
                "docker run failed for jail container `{name}`: {}",
                stderr.trim()
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }

    /// Removes the procedure's jail container (for cleanup or recovery testing).
    pub fn remove_container(
        &self,
        company: &ProjectSlug,
        procedure_id: &SnippetId,
    ) -> Result<(), String> {
        let name = self.container_name_for(company, procedure_id);
        let _ = Command::new("docker")
            .args(["rm", "-f", &name])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("failed to remove jail container `{name}`: {e}"))?;
        Ok(())
    }
}

/// Constructs the exact hardened `docker run` argument vector for one
/// per-procedure jail container (networkless, read-only, dropped capabilities,
/// zero host mounts, zero raw secrets).
pub fn docker_run_args(
    name: &str,
    company: &ProjectSlug,
    procedure_id: &SnippetId,
    image: &str,
) -> Vec<String> {
    vec![
        "run".into(),
        "-d".into(),
        "--name".into(),
        name.to_owned(),
        "--network".into(),
        "none".into(),
        "--read-only".into(),
        "--tmpfs".into(),
        "/tmp:rw,noexec,nosuid,size=64m".into(),
        "--cap-drop".into(),
        "ALL".into(),
        "--security-opt".into(),
        "no-new-privileges".into(),
        "--pids-limit".into(),
        "128".into(),
        "--memory".into(),
        "512m".into(),
        "--label".into(),
        "instrukt.jailed=true".into(),
        "--label".into(),
        format!("instrukt.company={}", company.as_str()),
        "--label".into(),
        format!("instrukt.procedure={}", procedure_id.as_str()),
        image.to_owned(),
    ]
}

fn inspect_container(name: &str) -> Result<Option<(String, bool)>, String> {
    let output = Command::new("docker")
        .args(["inspect", "--format", "{{.Id}} {{.State.Running}}", name])
        .output()
        .map_err(|e| format!("docker inspect failed: {e}"))?;
    if !output.status.success() {
        return Ok(None);
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut parts = text.split_whitespace();
    let Some(id) = parts.next() else {
        return Ok(None);
    };
    let running = parts.next() == Some("true");
    Ok(Some((id.to_owned(), running)))
}

impl ContainerDriver for DockerContainerDriver {
    fn run_attempt(
        &self,
        spec: &AttemptSpec<'_>,
        callbacks: &mut dyn AttemptCallbacks,
    ) -> Result<AttemptResult, AttemptFailure> {
        let container_id = self
            .ensure_container_running(spec.company, spec.procedure_id, spec.image)
            .map_err(|summary| AttemptFailure {
                kind: GatewayFailureKind::ProviderError,
                summary,
                streamed_any_text: false,
            })?;
        let name = self.container_name_for(spec.company, spec.procedure_id);

        let mut child = Command::new("docker")
            .args(["exec", "-i", &name, "node", "/app/jailed-pi-entry.mjs"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| AttemptFailure {
                kind: GatewayFailureKind::ProviderError,
                summary: format!("failed to exec Pi inside jail container: {e}"),
                streamed_any_text: false,
            })?;

        let Some(mut stdin) = child.stdin.take() else {
            let _ = child.kill();
            return Err(AttemptFailure {
                kind: GatewayFailureKind::ProviderError,
                summary: "jail container stdin unavailable".into(),
                streamed_any_text: false,
            });
        };
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            return Err(AttemptFailure {
                kind: GatewayFailureKind::ProviderError,
                summary: "jail container stdout unavailable".into(),
                streamed_any_text: false,
            });
        };

        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let mut streamed_any_text = false;
        let mut tools_verified = false;
        let mut observed_gateway_failure: Option<GatewayFailureKind> = None;
        let mut reply_text: Option<String> = None;
        let mut turn_error: Option<String> = None;

        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) => {
                    turn_error = Some(format!("failed reading jail frame: {e}"));
                    break;
                }
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let frame: Value = match serde_json::from_str(trimmed) {
                Ok(v) => v,
                Err(_) => continue,
            };
            match frame.get("type").and_then(Value::as_str) {
                Some("ready") => {
                    let start = serde_json::json!({
                        "type": "start_turn",
                        "provider": spec.candidate.provider,
                        "model": spec.candidate.model,
                        "system_prompt": spec.system_prompt,
                        "tool_description": spec.tool_description,
                        "history": spec.history,
                        "input": spec.input,
                    });
                    if write_frame(&mut stdin, &start).is_err() {
                        turn_error = Some("failed sending start_turn to jail container".into());
                        break;
                    }
                }
                Some("tools_verified") => {
                    let valid = frame
                        .get("tools")
                        .and_then(Value::as_array)
                        .is_some_and(|arr| {
                            arr.len() == 1 && arr[0].as_str() == Some("command_proxy")
                        });
                    if !valid {
                        turn_error = Some("jail tool invariant failed".into());
                        break;
                    }
                    tools_verified = true;
                }
                Some("http_request") => {
                    let id = frame.get("id").and_then(Value::as_u64).unwrap_or(0);
                    let method = frame
                        .get("method")
                        .and_then(Value::as_str)
                        .unwrap_or("POST")
                        .to_owned();
                    let path = frame
                        .get("path")
                        .and_then(Value::as_str)
                        .unwrap_or("/")
                        .to_owned();
                    let mut headers = BTreeMap::new();
                    if let Some(map) = frame.get("headers").and_then(Value::as_object) {
                        for (k, v) in map {
                            if let Some(s) = v.as_str() {
                                headers.insert(k.clone(), s.to_owned());
                            }
                        }
                    }
                    let body = frame
                        .get("body_b64")
                        .and_then(Value::as_str)
                        .and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok())
                        .unwrap_or_default();

                    let gw_req = GatewayRequest {
                        method,
                        path,
                        headers,
                        body,
                    };
                    match forward_request(spec.candidate, spec.api_key, &gw_req) {
                        Ok(resp) => {
                            if let Some(kind) = resp.failure_kind {
                                observed_gateway_failure = Some(kind);
                            }
                            let head = serde_json::json!({
                                "type": "http_response_head",
                                "id": id,
                                "status": resp.status,
                                "headers": resp.headers,
                            });
                            let _ = write_frame(&mut stdin, &head);
                            if !resp.body.is_empty() {
                                let chunk = serde_json::json!({
                                    "type": "http_response_chunk",
                                    "id": id,
                                    "chunk_b64": base64::engine::general_purpose::STANDARD.encode(&resp.body),
                                });
                                let _ = write_frame(&mut stdin, &chunk);
                            }
                            let end = serde_json::json!({
                                "type": "http_response_end",
                                "id": id,
                            });
                            let _ = write_frame(&mut stdin, &end);
                        }
                        Err(err) => {
                            observed_gateway_failure = Some(GatewayFailureKind::ProviderError);
                            let err_frame = serde_json::json!({
                                "type": "http_response_error",
                                "id": id,
                                "error": err.to_string(),
                            });
                            let _ = write_frame(&mut stdin, &err_frame);
                        }
                    }
                }
                Some("tool_call") => {
                    let id = frame.get("id").and_then(Value::as_u64).unwrap_or(0);
                    let kind = frame
                        .get("kind")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    let target = frame
                        .get("target")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    let arguments = frame.get("arguments").cloned().unwrap_or(Value::Null);
                    let res = callbacks.on_tool_call(ProxyCallRequest {
                        kind,
                        target,
                        arguments,
                    });
                    let reply = serde_json::json!({
                        "type": "tool_result",
                        "id": id,
                        "ok": res.ok,
                        "output": res.output,
                    });
                    if write_frame(&mut stdin, &reply).is_err() {
                        turn_error = Some("failed sending tool_result to jail container".into());
                        break;
                    }
                }
                Some("text_delta") => {
                    if let Some(delta) = frame.get("delta").and_then(Value::as_str) {
                        streamed_any_text = true;
                        callbacks.on_text_delta(delta);
                    }
                }
                Some("turn_done") => {
                    reply_text = Some(
                        frame
                            .get("text")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                    );
                    break;
                }
                Some("turn_error") => {
                    turn_error = Some(
                        frame
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("jailed Pi attempt failed")
                            .to_owned(),
                    );
                    break;
                }
                _ => {}
            }
        }

        drop(stdin);
        let status = child.wait();

        if let Some(msg) = turn_error {
            return Err(AttemptFailure {
                kind: observed_gateway_failure.unwrap_or(GatewayFailureKind::ProviderError),
                summary: sanitize_attempt_error(&msg),
                streamed_any_text,
            });
        }
        if !tools_verified {
            return Err(AttemptFailure {
                kind: GatewayFailureKind::ProviderError,
                summary: "jail container did not confirm single-tool invariant".into(),
                streamed_any_text,
            });
        }
        if let Ok(exit) = status
            && !exit.success()
            && reply_text.is_none()
        {
            return Err(AttemptFailure {
                kind: observed_gateway_failure.unwrap_or(GatewayFailureKind::ProviderError),
                summary: format!("jail Pi process exited with {exit}"),
                streamed_any_text,
            });
        }
        match reply_text {
            Some(text) => Ok(AttemptResult {
                container_id,
                reply_text: text,
                streamed_any_text,
            }),
            None => Err(AttemptFailure {
                kind: observed_gateway_failure.unwrap_or(GatewayFailureKind::ProviderError),
                summary: "jail Pi process ended without completing turn".into(),
                streamed_any_text,
            }),
        }
    }
}

fn write_frame(stdin: &mut std::process::ChildStdin, value: &Value) -> std::io::Result<()> {
    let line = serde_json::to_string(value).unwrap_or_else(|_| "{}".into());
    stdin.write_all(line.as_bytes())?;
    stdin.write_all(b"\n")?;
    stdin.flush()
}

fn sanitize_attempt_error(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(200)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "jailed attempt failed".to_owned()
    } else {
        trimmed.to_owned()
    }
}
