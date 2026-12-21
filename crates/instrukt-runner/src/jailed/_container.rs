//! Ephemeral per-turn networkless Docker container driver, crash-orphan
//! reaper, and framed stdio bridge to the pinned Pi SDK entrypoint
//! (`jailed-pi-entry.mjs`).
//!
//! Security boundary:
//! - One ephemeral container per turn attempt launched with `docker run --rm -i`,
//!   `--network none`, `--read-only`, `--tmpfs /tmp:rw,noexec,nosuid,size=64m`,
//!   `--cap-drop ALL`, `--security-opt no-new-privileges`, `--pids-limit 128`,
//!   `--memory 512m`, `--memory-swap 512m`, `--init`, `--log-driver none`,
//!   `--label instrukt.jail=true`, and zero host mounts.
//! - Visitors share zero `/tmp`, PID namespace, memory ceiling, or container
//!   lifetime. `--log-driver none` prevents framed stdio traffic (visitor
//!   prompts, history, replies) from persisting in Docker's host json-file logs.
//! - Zero raw provider API keys ever enter the container.
//! - A startup and periodic crash-orphan reaper removes any `instrukt.jail=true`
//!   container scoped to this home whose turn is no longer active or whose
//!   deadline has expired.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex};
use std::thread;
use std::time::Duration;

use base64::Engine as _;
use instrukt_core::config::{DEFAULT_JAILED_IMAGE, JailedProviderCandidate, SecretValue};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, SnippetId};
use instrukt_outside::CallMeter;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::_gateway::{GatewayFailureKind, GatewayRequest, forward_request_streaming};
use super::_helpdesk_db::HelpdeskStore;
use super::_proxy::{ProxyCallRequest, ProxyCallResponse};
use super::_store::is_turn_running;

const EMBEDDED_DOCKERFILE: &str = include_str!("../../assets/jailed-runtime/Dockerfile");
const EMBEDDED_PACKAGE_JSON: &str = include_str!("../../assets/jailed-runtime/package.json");
const EMBEDDED_PACKAGE_LOCK: &str = include_str!("../../assets/jailed-runtime/package-lock.json");
const EMBEDDED_PI_ENTRY: &str = include_str!("../../assets/jailed-runtime/jailed-pi-entry.mjs");

/// Maximum bytes retained from `docker run` stderr for diagnostics.
const MAX_STDERR_CAPTURE_BYTES: usize = 8 * 1024;

/// Default wall-clock deadline for one ephemeral jail turn attempt (5 minutes).
pub const DEFAULT_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Default per-process cap on concurrent ephemeral jail containers (4 × 512 MiB
/// = 2 GiB ceiling), protecting a company guest from unbounded stranger burst OOM.
pub const MAX_CONCURRENT_JAIL_CONTAINERS: usize = 4;

/// Canonical Docker label identifying ephemeral instrukt jail containers.
pub const JAIL_CONTAINER_LABEL: &str = "instrukt.jail=true";
pub const JAIL_HOME_LABEL_KEY: &str = "instrukt.home";
pub const JAIL_TURN_LABEL_KEY: &str = "instrukt.turn";
pub const JAIL_DEADLINE_LABEL_KEY: &str = "instrukt.deadline";

/// Legacy label used by pre-v68 shared per-procedure containers (reaped on upgrade).
const LEGACY_JAIL_CONTAINER_LABEL: &str = "instrukt.jailed=true";

static CONTAINER_NONCE: AtomicU64 = AtomicU64::new(1);

/// Tracks currently active in-process ephemeral jail container names and bounds
/// simultaneous container count per process.
struct ActiveRegistry {
    names: BTreeSet<String>,
}

static ACTIVE_CONTAINERS: LazyLock<(Mutex<ActiveRegistry>, Condvar)> = LazyLock::new(|| {
    (
        Mutex::new(ActiveRegistry {
            names: BTreeSet::new(),
        }),
        Condvar::new(),
    )
});

/// Structured history item hydrated into Pi's in-memory session on every attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub role: String,
    pub content: String,
    pub timestamp: i64,
}

/// Request handed to a container driver to execute one provider attempt.
pub struct AttemptSpec<'a> {
    pub home: &'a Home,
    pub company: &'a ProjectSlug,
    pub procedure_id: &'a SnippetId,
    pub turn_id: &'a str,
    pub attempt: u32,
    pub image: &'a str,
    pub candidate: &'a JailedProviderCandidate,
    pub api_key: &'a SecretValue,
    pub system_prompt: &'a str,
    pub tool_description: &'a str,
    pub history: &'a [HistoryEntry],
    pub input: &'a str,
    pub now: Timestamp,
    pub meter: Option<&'a CallMeter>,
}

/// Result of one provider attempt inside an ephemeral jail container.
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

/// Deterministic 16-hex home scope tag so orphan reaping never touches
/// containers belonging to another `INSTRUKT_HOME` or isolated test home on
/// the same Docker daemon.
pub fn home_label_tag(home: &Home) -> String {
    let canonical = home
        .root()
        .canonicalize()
        .unwrap_or_else(|_| home.root().to_path_buf());
    let mut hasher = Sha256::new();
    hasher.update(canonical.to_string_lossy().as_bytes());
    let digest = hex::encode(hasher.finalize());
    digest[..16].to_owned()
}

/// Generates a unique Docker container name for one ephemeral turn attempt.
pub fn ephemeral_container_name(
    prefix: Option<&str>,
    home_tag: &str,
    turn_id: &str,
    attempt: u32,
) -> String {
    let nonce = CONTAINER_NONCE.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let mut hasher = Sha256::new();
    hasher.update(home_tag.as_bytes());
    hasher.update(b":");
    hasher.update(turn_id.as_bytes());
    hasher.update(b":");
    hasher.update(attempt.to_le_bytes());
    hasher.update(pid.to_le_bytes());
    hasher.update(nonce.to_le_bytes());
    let digest = hex::encode(hasher.finalize());
    let base = format!("instrukt-jail-{}-{}", &home_tag[..8], &digest[..12]);
    match prefix {
        Some(p) if !p.is_empty() => format!("{p}-{base}"),
        _ => base,
    }
}

/// Metadata parsed from `docker ps -a` for one observed jail container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedJailContainer {
    pub id: String,
    pub name: String,
    pub state: String,
    pub turn_id: String,
    pub deadline_unix: Option<i64>,
}

/// Outcome of one crash-orphan container reaping pass.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReapReport {
    pub inspected: usize,
    pub removed: Vec<String>,
    pub legacy_removed: Vec<String>,
}

/// Production Docker container driver running Pi in a fresh ephemeral
/// networkless, read-only, capability-dropped container (`docker run --rm -i`)
/// per turn attempt.
#[derive(Debug, Clone)]
pub struct DockerContainerDriver {
    /// Optional prefix for container names (isolates tests cleanly without touching prod names).
    pub name_prefix: Option<String>,
    /// Maximum wall-clock duration allowed for one turn attempt before killing the container.
    pub attempt_timeout: Duration,
    /// Per-process concurrency ceiling for simultaneous ephemeral jail containers.
    pub max_concurrent: usize,
}

impl Default for DockerContainerDriver {
    fn default() -> Self {
        Self {
            name_prefix: None,
            attempt_timeout: DEFAULT_ATTEMPT_TIMEOUT,
            max_concurrent: MAX_CONCURRENT_JAIL_CONTAINERS,
        }
    }
}

/// Guard holding an in-process concurrency slot and active container name;
/// removes the container forcefully on drop if the attempt did not exit cleanly.
struct ActiveContainerGuard {
    name: String,
    needs_force_rm: bool,
}

impl ActiveContainerGuard {
    fn acquire(name: String, max_concurrent: usize) -> Self {
        let cap = max_concurrent.max(1);
        let (lock, cv) = &*ACTIVE_CONTAINERS;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        while guard.names.len() >= cap {
            guard = cv.wait(guard).unwrap_or_else(|e| e.into_inner());
        }
        guard.names.insert(name.clone());
        Self {
            name,
            needs_force_rm: true,
        }
    }

    fn mark_clean_exit(&mut self) {
        self.needs_force_rm = false;
    }
}

impl Drop for ActiveContainerGuard {
    fn drop(&mut self) {
        if self.needs_force_rm {
            force_remove_container(&self.name);
        }
        let (lock, cv) = &*ACTIVE_CONTAINERS;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        guard.names.remove(&self.name);
        cv.notify_one();
    }
}

/// Parameters defining one ephemeral `docker run --rm -i` invocation.
pub struct EphemeralRunSpec<'a> {
    pub name: &'a str,
    pub home_tag: &'a str,
    pub company: &'a ProjectSlug,
    pub procedure_id: &'a SnippetId,
    pub turn_id: &'a str,
    pub deadline_unix: i64,
    pub image: &'a str,
}

/// Constructs the exact hardened ephemeral `docker run --rm -i` argument vector
/// for one jailed turn attempt (networkless, read-only, dropped capabilities,
/// zero host mounts, zero raw secrets, `--log-driver none`, `instrukt.jail=true`).
pub fn docker_run_args(spec: &EphemeralRunSpec<'_>) -> Vec<String> {
    vec![
        "run".into(),
        "--rm".into(),
        "-i".into(),
        "--name".into(),
        spec.name.to_owned(),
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
        "--memory-swap".into(),
        "512m".into(),
        "--init".into(),
        "--log-driver".into(),
        "none".into(),
        "--label".into(),
        JAIL_CONTAINER_LABEL.into(),
        "--label".into(),
        format!("{JAIL_HOME_LABEL_KEY}={}", spec.home_tag),
        "--label".into(),
        format!("instrukt.company={}", spec.company.as_str()),
        "--label".into(),
        format!("instrukt.procedure={}", spec.procedure_id.as_str()),
        "--label".into(),
        format!("{JAIL_TURN_LABEL_KEY}={}", spec.turn_id),
        "--label".into(),
        format!("{JAIL_DEADLINE_LABEL_KEY}={}", spec.deadline_unix),
        spec.image.to_owned(),
        "node".into(),
        "/app/jailed-pi-entry.mjs".into(),
    ]
}

fn ensure_image_available(image: &str) -> Result<(), String> {
    if !docker_image_exists(image)? {
        if image == DEFAULT_JAILED_IMAGE {
            build_jailed_image(image)?;
        } else {
            return Err(format!(
                "configured jail image `{image}` is not present in local Docker; build or load it (or run `instrukt jail build-image --tag {image}`)"
            ));
        }
    }
    Ok(())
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

fn force_remove_container(id_or_name: &str) {
    let _ = Command::new("docker")
        .args(["rm", "-f", id_or_name])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Pure reaping decision for one observed `instrukt.jail=true` container scoped
/// to this home. Never reaps an in-process active container or a live in-flight
/// turn still within its deadline.
pub fn should_reap_container(
    container: &ObservedJailContainer,
    active_names: &BTreeSet<String>,
    is_turn_active: impl Fn(&str) -> bool,
    now_unix: i64,
) -> bool {
    if active_names.contains(&container.name) {
        return false;
    }
    let live_state = container.state.eq_ignore_ascii_case("running")
        || container.state.eq_ignore_ascii_case("created");
    if !live_state {
        return true;
    }
    if container
        .deadline_unix
        .is_none_or(|deadline| deadline <= now_unix)
    {
        return true;
    }
    if !container.turn_id.is_empty() && !is_turn_active(&container.turn_id) {
        return true;
    }
    false
}

/// Lightweight startup and periodic safety reaper removing orphaned
/// `label=instrukt.jail=true` containers belonging to `home` (plus any legacy
/// pre-upgrade shared `instrukt.jailed=true` containers lacking home/deadline
/// labels). Safe on Docker-free hosts (logs at debug level and returns empty).
pub fn reap_orphaned_containers(home: &Home, now: Timestamp) -> ReapReport {
    let mut report = ReapReport::default();
    let home_tag = home_label_tag(home);
    let now_unix = now.as_second();

    let output = match Command::new("docker")
        .args([
            "ps",
            "-a",
            "--filter",
            &format!("label={JAIL_CONTAINER_LABEL}"),
            "--filter",
            &format!("label={JAIL_HOME_LABEL_KEY}={home_tag}"),
            "--format",
            "{{.ID}}\t{{.Names}}\t{{.State}}\t{{.Label \"instrukt.turn\"}}\t{{.Label \"instrukt.deadline\"}}",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
    {
        Ok(out) if out.status.success() => out,
        Ok(out) => {
            tracing::debug!(
                event = "jailed_orphan_reaper_skipped",
                stderr = %String::from_utf8_lossy(&out.stderr).trim(),
                "docker ps unavailable; skipping jailed orphan container reaper"
            );
            return report;
        }
        Err(error) => {
            tracing::debug!(
                event = "jailed_orphan_reaper_skipped",
                error = %error,
                "docker binary unavailable; skipping jailed orphan container reaper"
            );
            return report;
        }
    };

    let active_snapshot: BTreeSet<String> = {
        let (lock, _) = &*ACTIVE_CONTAINERS;
        lock.lock().map(|g| g.names.clone()).unwrap_or_default()
    };
    let helpdesk = HelpdeskStore::new(home);

    let stdout = String::from_utf8_lossy(&output.stdout);
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split('\t');
        let Some(id) = parts.next().filter(|s| !s.is_empty()) else {
            continue;
        };
        let name = parts.next().unwrap_or("").to_owned();
        let state = parts.next().unwrap_or("").to_owned();
        let turn_id = parts.next().unwrap_or("").to_owned();
        let deadline_unix = parts.next().and_then(|s| s.trim().parse::<i64>().ok());

        let observed = ObservedJailContainer {
            id: id.to_owned(),
            name,
            state,
            turn_id,
            deadline_unix,
        };
        report.inspected += 1;

        if should_reap_container(
            &observed,
            &active_snapshot,
            |tid| is_turn_running(&helpdesk, tid).unwrap_or(true),
            now_unix,
        ) {
            force_remove_container(&observed.id);
            tracing::info!(
                event = "jailed_orphan_container_reaped",
                container_id = %observed.id,
                container_name = %observed.name,
                turn_id = %observed.turn_id,
                state = %observed.state,
                "reaped orphaned jailed container"
            );
            report.removed.push(observed.name);
        }
    }

    // Also reap legacy pre-v68 shared per-procedure containers (`instrukt.jailed=true`
    // without `instrukt.home` or `instrukt.deadline` labels) matching the standard
    // `instrukt-jail-<16hex>` name pattern.
    if let Ok(legacy_out) = Command::new("docker")
        .args([
            "ps",
            "-a",
            "--filter",
            &format!("label={LEGACY_JAIL_CONTAINER_LABEL}"),
            "--format",
            "{{.ID}}\t{{.Names}}\t{{.Label \"instrukt.home\"}}\t{{.Label \"instrukt.deadline\"}}",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        && legacy_out.status.success()
    {
        for line in String::from_utf8_lossy(&legacy_out.stdout).lines() {
            let mut parts = line.trim().split('\t');
            let Some(id) = parts.next().filter(|s| !s.is_empty()) else {
                continue;
            };
            let name = parts.next().unwrap_or("");
            let legacy_home = parts.next().unwrap_or("");
            let legacy_deadline = parts.next().unwrap_or("");
            let is_legacy_shared_name = name.starts_with("instrukt-jail-")
                && name.len() == "instrukt-jail-".len() + 16
                && name["instrukt-jail-".len()..]
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit());
            if legacy_home.is_empty() && legacy_deadline.is_empty() && is_legacy_shared_name {
                force_remove_container(id);
                tracing::info!(
                    event = "jailed_legacy_container_reaped",
                    container_id = %id,
                    container_name = %name,
                    "reaped legacy shared jailed container"
                );
                report.legacy_removed.push(name.to_owned());
            }
        }
    }

    report
}

impl ContainerDriver for DockerContainerDriver {
    fn run_attempt(
        &self,
        spec: &AttemptSpec<'_>,
        callbacks: &mut dyn AttemptCallbacks,
    ) -> Result<AttemptResult, AttemptFailure> {
        ensure_image_available(spec.image).map_err(AttemptFailure::container_runtime)?;

        let home_tag = home_label_tag(spec.home);
        let container_name = ephemeral_container_name(
            self.name_prefix.as_deref(),
            &home_tag,
            spec.turn_id,
            spec.attempt,
        );
        let timeout_secs = i64::try_from(self.attempt_timeout.as_secs()).unwrap_or(300);
        let deadline_unix = spec.now.as_second().saturating_add(timeout_secs);
        let mut active_guard =
            ActiveContainerGuard::acquire(container_name.clone(), self.max_concurrent);

        let run_args = docker_run_args(&EphemeralRunSpec {
            name: &container_name,
            home_tag: &home_tag,
            company: spec.company,
            procedure_id: spec.procedure_id,
            turn_id: spec.turn_id,
            deadline_unix,
            image: spec.image,
        });

        let mut child = Command::new("docker")
            .args(&run_args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                AttemptFailure::container_runtime(format!(
                    "failed to launch ephemeral jail container `{container_name}`: {e}"
                ))
            })?;

        let Some(stdin_raw) = child.stdin.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(AttemptFailure::container_runtime(
                "jail container stdin unavailable",
            ));
        };
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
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

        // Watchdog enforces the per-attempt timeout by forcefully removing the
        // container if the turn hangs past `self.attempt_timeout`.
        let watchdog_state = Arc::new((Mutex::new((false, false)), Condvar::new()));
        let watchdog_handle = {
            let state = Arc::clone(&watchdog_state);
            let cname = container_name.clone();
            let timeout = self.attempt_timeout;
            thread::spawn(move || {
                let (lock, cv) = &*state;
                let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                if !guard.0 {
                    let (new_guard, wait_res) = cv
                        .wait_timeout(guard, timeout)
                        .unwrap_or_else(|e| e.into_inner());
                    guard = new_guard;
                    if !guard.0 && wait_res.timed_out() {
                        guard.1 = true;
                        drop(guard);
                        force_remove_container(&cname);
                    }
                }
            })
        };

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
        let timed_out = {
            let (lock, cv) = &*watchdog_state;
            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            guard.0 = true;
            let timed_out = guard.1;
            cv.notify_one();
            timed_out
        };
        let _ = watchdog_handle.join();
        for handle in http_workers {
            let _ = handle.join();
        }
        let stderr_tail = stderr_handle
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        let observed_failure = observed_gateway_failure.lock().ok().and_then(|g| *g);

        if status.as_ref().is_ok_and(|s| s.success()) && !timed_out {
            active_guard.mark_clean_exit();
        }

        if timed_out {
            return Err(AttemptFailure {
                kind: GatewayFailureKind::ProviderError,
                summary: format!(
                    "jailed turn container timed out after {}s",
                    self.attempt_timeout.as_secs()
                ),
                streamed_any_text,
                is_container_runtime: false,
            });
        }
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
                container_id: container_name,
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

/// Content digest of the embedded jailed-runtime Docker build assets, used by
/// tests to enforce bumping `DEFAULT_JAILED_IMAGE` whenever assets change.
#[cfg(test)]
fn embedded_assets_digest() -> String {
    let mut hasher = Sha256::new();
    for part in [
        EMBEDDED_DOCKERFILE,
        EMBEDDED_PACKAGE_JSON,
        EMBEDDED_PACKAGE_LOCK,
        EMBEDDED_PI_ENTRY,
    ] {
        hasher.update(part.as_bytes());
        hasher.update([0]);
    }
    hex::encode(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docker_run_args_enforce_ephemeral_hardening_and_zero_logging() {
        let company = ProjectSlug::parse("acme").unwrap();
        let proc_id = SnippetId::parse("company/procedure/help-desk").unwrap();
        let args = docker_run_args(&EphemeralRunSpec {
            name: "instrukt-jail-deadbeef-123456789abc",
            home_tag: "deadbeef01234567",
            company: &company,
            procedure_id: &proc_id,
            turn_id: "jturn_abc",
            deadline_unix: 1_800_000_000,
            image: DEFAULT_JAILED_IMAGE,
        });
        assert_eq!(args[0], "run");
        assert!(args.contains(&"--rm".to_owned()));
        assert!(args.contains(&"-i".to_owned()));
        assert!(!args.contains(&"-d".to_owned()));
        assert!(args.windows(2).any(|w| w == ["--network", "none"]));
        assert!(args.contains(&"--read-only".to_owned()));
        assert!(args.windows(2).any(|w| w == ["--cap-drop", "ALL"]));
        assert!(args.windows(2).any(|w| w == ["--log-driver", "none"]));
        assert!(args.windows(2).any(|w| w == ["--memory-swap", "512m"]));
        assert!(args.contains(&"--init".to_owned()));
        assert!(
            args.windows(2)
                .any(|w| w == ["--label", "instrukt.jail=true"])
        );
        assert!(
            args.windows(2)
                .any(|w| w == ["--label", "instrukt.home=deadbeef01234567"])
        );
        assert!(
            args.windows(2)
                .any(|w| w == ["--label", "instrukt.turn=jturn_abc"])
        );
        assert!(
            args.windows(2)
                .any(|w| w == ["--label", "instrukt.deadline=1800000000"])
        );
        assert!(
            !args
                .iter()
                .any(|a| a == "-v" || a == "--volume" || a == "--mount")
        );
        assert_eq!(
            &args[args.len() - 2..],
            ["node", "/app/jailed-pi-entry.mjs"]
        );
    }

    #[test]
    fn orphan_reaper_keeps_active_turns_and_reaps_expired_exited_or_finished() {
        let mut active = BTreeSet::new();
        active.insert("in-process-turn".to_owned());

        let live_in_process = ObservedJailContainer {
            id: "c1".into(),
            name: "in-process-turn".into(),
            state: "running".into(),
            turn_id: "t1".into(),
            deadline_unix: Some(100), // even past deadline, local watchdog owns it
        };
        assert!(!should_reap_container(
            &live_in_process,
            &active,
            |_| false,
            200
        ));

        let live_other_process = ObservedJailContainer {
            id: "c2".into(),
            name: "cli-turn".into(),
            state: "running".into(),
            turn_id: "t2".into(),
            deadline_unix: Some(500),
        };
        assert!(!should_reap_container(
            &live_other_process,
            &active,
            |id| id == "t2",
            200
        ));

        let finished_turn_orphan = ObservedJailContainer {
            id: "c3".into(),
            name: "crashed-turn".into(),
            state: "running".into(),
            turn_id: "t3".into(),
            deadline_unix: Some(500),
        };
        assert!(should_reap_container(
            &finished_turn_orphan,
            &active,
            |_| false,
            200
        ));

        let expired_turn_orphan = ObservedJailContainer {
            id: "c4".into(),
            name: "expired-turn".into(),
            state: "running".into(),
            turn_id: "t4".into(),
            deadline_unix: Some(150),
        };
        assert!(should_reap_container(
            &expired_turn_orphan,
            &active,
            |_| true,
            200
        ));

        let exited_orphan = ObservedJailContainer {
            id: "c5".into(),
            name: "exited-turn".into(),
            state: "exited".into(),
            turn_id: "t5".into(),
            deadline_unix: Some(500),
        };
        assert!(should_reap_container(
            &exited_orphan,
            &active,
            |_| true,
            200
        ));

        // Freshly starting container in Docker `state=created` from another OS
        // process (e.g. concurrent `instrukt tick` observing `instrukt jail run`)
        // is in-flight while within its deadline and backed by a running turn.
        let starting_live_created = ObservedJailContainer {
            id: "c6".into(),
            name: "starting-turn".into(),
            state: "created".into(),
            turn_id: "t6".into(),
            deadline_unix: Some(500),
        };
        assert!(!should_reap_container(
            &starting_live_created,
            &active,
            |id| id == "t6",
            200
        ));

        // A stuck `created` container past its deadline or without a running
        // turn is still reaped.
        let expired_created = ObservedJailContainer {
            id: "c7".into(),
            name: "expired-created".into(),
            state: "created".into(),
            turn_id: "t7".into(),
            deadline_unix: Some(150),
        };
        assert!(should_reap_container(
            &expired_created,
            &active,
            |_| true,
            200
        ));

        let inactive_created = ObservedJailContainer {
            id: "c8".into(),
            name: "inactive-created".into(),
            state: "created".into(),
            turn_id: "t8".into(),
            deadline_unix: Some(500),
        };
        assert!(should_reap_container(
            &inactive_created,
            &active,
            |_| false,
            200
        ));
    }

    #[test]
    fn default_jailed_image_tag_tracks_embedded_assets_digest() {
        // Bump `DEFAULT_JAILED_IMAGE` in `instrukt-core/src/config/_jailed.rs`
        // AND update this pinned digest whenever `assets/jailed-runtime/*`
        // changes so local Docker caches do not silently reuse a stale image.
        assert_eq!(DEFAULT_JAILED_IMAGE, "instrukt-jailed-pi:1.10.0-2");
        assert_eq!(
            embedded_assets_digest(),
            "b7857bae2e75dc0b49032fa08f59d558856ab8df0da86d4606a29f6ceedcf194",
            "embedded jailed-runtime assets changed — bump DEFAULT_JAILED_IMAGE and update this digest"
        );
    }
}
