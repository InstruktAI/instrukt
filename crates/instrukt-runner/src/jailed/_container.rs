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
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

use base64::Engine as _;
use instrukt_core::config::{DEFAULT_JAILED_IMAGE, JailedProviderCandidate, SecretValue};
use instrukt_core::fsx;
use instrukt_core::ids::{ProjectSlug, SnippetId};
use instrukt_outside::CallMeter;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::_gateway::{GatewayFailureKind, GatewayRequest, forward_request_streaming};
use super::_proxy::{ProxyCallRequest, ProxyCallResponse};

const EMBEDDED_DOCKERFILE: &str = include_str!("../../assets/jailed-runtime/Dockerfile");
const EMBEDDED_PACKAGE_JSON: &str = include_str!("../../assets/jailed-runtime/package.json");
const EMBEDDED_PACKAGE_LOCK: &str = include_str!("../../assets/jailed-runtime/package-lock.json");
const EMBEDDED_PI_ENTRY: &str = include_str!("../../assets/jailed-runtime/jailed-pi-entry.mjs");

/// Maximum bytes retained from `docker exec` stderr for diagnostics.
const MAX_STDERR_CAPTURE_BYTES: usize = 8 * 1024;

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
    pub meter: Option<&'a CallMeter>,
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
    /// True when the container runtime / Docker image failed before any
    /// provider call ran (must not be reported as API-key exhaustion).
    pub is_container_runtime: bool,
}

impl AttemptFailure {
    pub fn container_runtime(summary: impl Into<String>) -> Self {
        Self {
            kind: GatewayFailureKind::ProviderError,
            summary: summary.into(),
            streamed_any_text: false,
            is_container_runtime: true,
        }
    }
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

        if !docker_image_exists(image)? {
            if image == DEFAULT_JAILED_IMAGE {
                build_jailed_image(image)?;
            } else {
                return Err(format!(
                    "configured jail image `{image}` is not present in local Docker; build or load it (or run `instrukt jail build-image --tag {image}`)"
                ));
            }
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

fn docker_image_exists(image: &str) -> Result<bool, String> {
    let output = Command::new("docker")
        .args(["image", "inspect", image])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("docker image inspect failed: {e}"))?;
    Ok(output.status.success())
}

/// Builds the pinned jailed Pi Docker image from the release-embedded assets
/// (`Dockerfile`, `package.json`, `package-lock.json`, `jailed-pi-entry.mjs`)
/// without requiring a source checkout on the company guest.
pub fn build_jailed_image(tag: &str) -> Result<(), String> {
    let context_dir = fsx::temp_dir(tempfile::Builder::new().prefix("instrukt-jailed-image-"))
        .map_err(|e| format!("failed creating temporary jail image build context: {e}"))?;
    let root = context_dir.path();
    fsx::write(root.join("Dockerfile"), EMBEDDED_DOCKERFILE)
        .map_err(|e| format!("failed writing embedded jail Dockerfile: {e}"))?;
    fsx::write(root.join("package.json"), EMBEDDED_PACKAGE_JSON)
        .map_err(|e| format!("failed writing embedded jail package.json: {e}"))?;
    fsx::write(root.join("package-lock.json"), EMBEDDED_PACKAGE_LOCK)
        .map_err(|e| format!("failed writing embedded jail package-lock.json: {e}"))?;
    fsx::write(root.join("jailed-pi-entry.mjs"), EMBEDDED_PI_ENTRY)
        .map_err(|e| format!("failed writing embedded jail Pi entrypoint: {e}"))?;

    let output = Command::new("docker")
        .args(["build", "-t", tag])
        .arg(root)
        .output()
        .map_err(|e| format!("failed running `docker build` for `{tag}`: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "docker build failed for jail image `{tag}`: {}",
            sanitize_attempt_error(stderr.trim())
        ));
    }
    Ok(())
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
            .map_err(AttemptFailure::container_runtime)?;
        let name = self.container_name_for(spec.company, spec.procedure_id);

        let mut child = Command::new("docker")
            .args(["exec", "-i", &name, "node", "/app/jailed-pi-entry.mjs"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                AttemptFailure::container_runtime(format!(
                    "failed to exec Pi inside jail container: {e}"
                ))
            })?;

        let Some(stdin_raw) = child.stdin.take() else {
            let _ = child.kill();
            return Err(AttemptFailure::container_runtime(
                "jail container stdin unavailable",
            ));
        };
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            return Err(AttemptFailure::container_runtime(
                "jail container stdout unavailable",
            ));
        };
        let stderr_handle = child.stderr.take().map(|stderr| {
            thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = stderr
                    .take(MAX_STDERR_CAPTURE_BYTES as u64)
                    .read_to_end(&mut buf);
                String::from_utf8_lossy(&buf).into_owned()
            })
        });

        let stdin_shared: Arc<Mutex<Option<ChildStdin>>> = Arc::new(Mutex::new(Some(stdin_raw)));
        let observed_gateway_failure: Arc<Mutex<Option<GatewayFailureKind>>> =
            Arc::new(Mutex::new(None));
        let mut http_workers: Vec<thread::JoinHandle<()>> = Vec::new();

        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let mut streamed_any_text = false;
        let mut tools_verified = false;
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
                    if write_shared_frame(&stdin_shared, &start).is_err() {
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
                    let candidate_owned = spec.candidate.clone();
                    let api_key_owned = SecretValue::new(spec.api_key.expose().to_owned());
                    let meter_owned = spec.meter.cloned();
                    let stdin_clone = Arc::clone(&stdin_shared);
                    let fail_clone = Arc::clone(&observed_gateway_failure);
                    http_workers.push(thread::spawn(move || {
                        let res = forward_request_streaming(
                            &candidate_owned,
                            &api_key_owned,
                            &gw_req,
                            meter_owned.as_ref(),
                            |status, resp_headers| {
                                let head = serde_json::json!({
                                    "type": "http_response_head",
                                    "id": id,
                                    "status": status,
                                    "headers": resp_headers,
                                });
                                write_shared_frame(&stdin_clone, &head).map_err(|e| e.to_string())
                            },
                            |chunk_bytes| {
                                let chunk = serde_json::json!({
                                    "type": "http_response_chunk",
                                    "id": id,
                                    "chunk_b64": base64::engine::general_purpose::STANDARD.encode(chunk_bytes),
                                });
                                write_shared_frame(&stdin_clone, &chunk).map_err(|e| e.to_string())
                            },
                        );
                        match res {
                            Ok(failure_kind) => {
                                if let Some(kind) = failure_kind
                                    && let Ok(mut guard) = fail_clone.lock()
                                {
                                    *guard = Some(kind);
                                }
                                let end = serde_json::json!({
                                    "type": "http_response_end",
                                    "id": id,
                                });
                                let _ = write_shared_frame(&stdin_clone, &end);
                            }
                            Err(err) => {
                                if let Ok(mut guard) = fail_clone.lock() {
                                    *guard = Some(GatewayFailureKind::ProviderError);
                                }
                                let err_frame = serde_json::json!({
                                    "type": "http_response_error",
                                    "id": id,
                                    "error": err.to_string(),
                                });
                                let _ = write_shared_frame(&stdin_clone, &err_frame);
                            }
                        }
                    }));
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
                    if write_shared_frame(&stdin_shared, &reply).is_err() {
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

        if let Ok(mut guard) = stdin_shared.lock() {
            guard.take();
        }
        let status = child.wait();
        for handle in http_workers {
            let _ = handle.join();
        }
        let stderr_tail = stderr_handle
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        let observed_failure = observed_gateway_failure.lock().ok().and_then(|g| *g);

        if let Some(msg) = turn_error {
            return Err(AttemptFailure {
                kind: observed_failure.unwrap_or(GatewayFailureKind::ProviderError),
                summary: sanitize_attempt_error(&msg),
                streamed_any_text,
                is_container_runtime: false,
            });
        }
        if !tools_verified {
            let detail = if stderr_tail.trim().is_empty() {
                "jail container did not confirm single-tool invariant".to_owned()
            } else {
                format!(
                    "jail container did not confirm single-tool invariant: {}",
                    sanitize_attempt_error(&stderr_tail)
                )
            };
            return Err(AttemptFailure::container_runtime(detail));
        }
        if let Ok(exit) = status
            && !exit.success()
            && reply_text.is_none()
        {
            let summary = if stderr_tail.trim().is_empty() {
                format!("jail Pi process exited with {exit}")
            } else {
                format!(
                    "jail Pi process exited with {exit}: {}",
                    sanitize_attempt_error(&stderr_tail)
                )
            };
            return Err(AttemptFailure {
                kind: observed_failure.unwrap_or(GatewayFailureKind::ProviderError),
                summary,
                streamed_any_text,
                is_container_runtime: observed_failure.is_none(),
            });
        }
        match reply_text {
            Some(text) => Ok(AttemptResult {
                container_id,
                reply_text: text,
                streamed_any_text,
            }),
            None => Err(AttemptFailure {
                kind: observed_failure.unwrap_or(GatewayFailureKind::ProviderError),
                summary: "jail Pi process ended without completing turn".into(),
                streamed_any_text,
                is_container_runtime: false,
            }),
        }
    }
}

fn write_shared_frame(
    stdin_shared: &Arc<Mutex<Option<ChildStdin>>>,
    value: &Value,
) -> std::io::Result<()> {
    let mut guard = stdin_shared
        .lock()
        .map_err(|_| std::io::Error::other("jail stdin lock poisoned"))?;
    let Some(stdin) = guard.as_mut() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "jail stdin closed",
        ));
    };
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
