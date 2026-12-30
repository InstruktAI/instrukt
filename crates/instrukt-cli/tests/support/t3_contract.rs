//! Release-only fixture: all runtime state and child processes belong to one temporary home.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "contract fixture failures fail its single acceptance test"
)]
use crate::common::{self, TestEnv};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use instrukt_core::{
    config::{AgentSelection, company_repository},
    home::Home,
    ids::{ProjectSlug, SessionId, SessionRef},
};
use instrukt_runner::process;
use instrukt_runtime::{
    Capability, CapacityReport, DispatchError, ExecutionRootMode, InputState, NativeLaunch,
    ProjectFetch, RuntimeAdapter, RuntimeError, RuntimeStart, SessionState, TurnFile,
    WorktreeActivity, cold_text::Role,
};
use instrukt_runtime_t3::T3;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use tungstenite::{Message, client::IntoClientRequest};

pub const TEST: &str = "t3_contract::a_release_and_its_fake_are_checked_without_a_model_account";
pub const VERSION: &str = include_str!("../../../instrukt-runtime-t3/t3.version");
pub const WORKTREE_IDLE_THREAD: &str = "contract-wt-idle";
pub const WORKTREE_ACTIVE_THREAD: &str = "contract-wt-active";
const BOUND: Duration = Duration::from_secs(20);
const REAL_WORKER_TIMEOUT: Duration = Duration::from_secs(180);
const FAKE_WORKER_TIMEOUT: Duration = Duration::from_secs(60);

pub fn download(env: &TestEnv, version: &str) -> Result<PathBuf> {
    ensure!(
        !version.is_empty()
            && version
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c)),
        "invalid release version"
    );
    let platform = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "linux-x64",
        ("macos", "aarch64") => "darwin-arm64",
        _ => bail!("unsupported contract host"),
    };
    let asset = format!("t3-{version}-{platform}.tar.gz");
    for name in [asset.as_str(), "SHA256SUMS"] {
        let mut command = env.command(&common::tool_executable("curl"), env.home());
        command
            .args([
                "--fail",
                "--silent",
                "--show-error",
                "--location",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--max-time",
                "120",
                "--output",
            ])
            .arg(env.path(name))
            .arg(format!(
                "https://github.com/pingdotgg/t3code/releases/download/v{version}/{name}"
            ));
        ensure!(
            process::output(&mut command, None, Duration::from_secs(130))?
                .status
                .success(),
            "release asset acquisition failed: {name}"
        );
    }
    let sums = fs::read_to_string(env.path("SHA256SUMS"))?;
    let matches: Vec<_> = sums
        .lines()
        .filter_map(|line| line.split_once("  "))
        .filter(|(_, name)| *name == asset)
        .collect();
    ensure!(matches.len() == 1, "checksum entry is missing or ambiguous");
    let digest = hex::encode(Sha256::digest(fs::read(env.path(&asset))?));
    ensure!(digest == matches[0].0, "release checksum mismatch");
    // The archive's top-level directory name varies between releases, so its
    // contents go into a directory named here, as T3's own installer does.
    let release_dir = env.home().join(format!("t3-{version}-{platform}"));
    fs::create_dir(&release_dir)?;
    let mut tar = env.command(&common::tool_executable("tar"), env.home());
    tar.arg("-xzf")
        .arg(env.path(&asset))
        .arg("-C")
        .arg(&release_dir)
        .arg("--strip-components=1");
    ensure!(
        process::output(&mut tar, None, BOUND)?.status.success(),
        "release extraction failed"
    );
    let binary = release_dir.join("t3");
    ensure!(binary.is_file(), "release executable is missing");
    fs::write(
        env.path("release.json"),
        json!({"version":version,"archive":asset,"sha256":digest,"platform":platform}).to_string(),
    )?;
    Ok(binary)
}

/// Stages the already-verified release bundle inside `env`'s disposable home so
/// a second worker satisfies the installed-T3 isolation check without
/// re-downloading or duplicating the archive's disk footprint.
pub fn stage_binary(release_binary: &Path, env: &TestEnv) -> Result<()> {
    let release_dir = release_binary.parent().context("release directory")?;
    let dir_name = release_dir.file_name().context("release directory name")?;
    let binary_name = release_binary.file_name().context("release binary name")?;
    let dest_dir = env.home().join(dir_name);
    link_tree(release_dir, &dest_dir)?;
    fs::remove_file(env.path("runtime-bin/t3"))?;
    std::os::unix::fs::symlink(dest_dir.join(binary_name), env.path("runtime-bin/t3"))?;
    Ok(())
}

fn link_tree(source: &Path, destination: &Path) -> Result<()> {
    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let src = entry.path();
        let dst = destination.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            link_tree(&src, &dst)?;
        } else if kind.is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(&src)?, &dst)?;
        } else {
            fs::hard_link(&src, &dst)?;
        }
    }
    Ok(())
}

fn worker_timeout(stage: &str) -> Duration {
    match stage {
        "fake" => FAKE_WORKER_TIMEOUT,
        _ => REAL_WORKER_TIMEOUT,
    }
}

pub fn worker_command(env: &TestEnv, stage: &str, root: &Path) -> Result<Command> {
    let mut command = env.command(&std::env::current_exe()?, root);
    command
        .args(["--exact", TEST, "--nocapture"])
        .env("T3_CONTRACT_STAGE", stage)
        .env("T3_CONTRACT_ROOT", root);
    Ok(command)
}

pub fn run_worker(mut command: Command, stage: &str) -> Result<()> {
    let output = process::output(&mut command, None, worker_timeout(stage))?;
    // Worker diagnostics identify operations, never credentials or conversation text.
    ensure!(
        output.status.success(),
        "{stage} contract worker failed: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

pub fn worker(env: &TestEnv, stage: &str, root: &Path) -> Result<()> {
    run_worker(worker_command(env, stage, root)?, stage)
}

pub fn cli(args: &[&str], input: Option<&str>) -> Result<String> {
    let mut invocation = process::Invocation::program("t3", args);
    if let Some(input) = input {
        invocation = invocation.input(input.as_bytes());
    }
    let output = invocation.run(BOUND)?;
    ensure!(
        output.success,
        "T3 command failed at {}",
        args.first().unwrap_or(&"CLI")
    );
    Ok(output.stdout)
}

pub struct Server {
    child: Child,
}
impl Server {
    pub fn start(root: &Path) -> Result<Self> {
        let base = std::env::var("T3CODE_HOME")?;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        drop(listener);
        let log = fs::File::create(root.join("server-private.log"))?;
        let mut command = Command::new("t3");
        command
            .args([
                "--base-dir",
                &base,
                "--no-browser",
                "--host",
                "127.0.0.1",
                "--port",
                &port.to_string(),
                "--auto-bootstrap-project-from-cwd",
            ])
            .arg(root.join("project"))
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log);
        // The server inherits the worker group owned by the parent test.
        let child = command.spawn()?;
        let mut server = Self { child };
        let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        common::wait_until("isolated T3 descriptor and listener", BOUND, || {
            if server.child.try_wait().unwrap().is_some() {
                panic!(
                    "isolated T3 stopped before readiness; private log retained in its temporary fixture"
                );
            }
            descriptor_port(Path::new(&base)).is_ok_and(|advertised| advertised == port)
                && TcpStream::connect_timeout(&address, Duration::from_millis(100)).is_ok()
        });
        Ok(server)
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        if let Some(pid) = rustix::process::Pid::from_raw(self.child.id() as i32)
            && let Err(error) = rustix::process::kill_process(pid, rustix::process::Signal::TERM)
            && error != rustix::io::Errno::SRCH
        {
            eprintln!("T3 termination failed: {error}");
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        if matches!(self.child.try_wait(), Ok(None)) {
            self.child.kill().expect("owned T3 process cleanup");
        }
        self.child.wait().expect("owned T3 reap");
    }
}

pub struct Token {
    pub secret: String,
    id: String,
    revoked: bool,
}
impl Token {
    pub fn issue(operate: bool) -> Result<Self> {
        let mut scopes = vec!["orchestration:read"];
        if operate {
            scopes.push("orchestration:operate");
        }
        Self::scoped(&scopes)
    }
    pub fn scoped(scopes: &[&str]) -> Result<Self> {
        let mut args = vec![
            "auth",
            "session",
            "issue",
            "--ttl",
            "5m",
            "--token-only",
            "--label",
            "instrukt-contract",
        ];
        for scope in scopes {
            args.extend(["--scope", scope]);
        }
        let secret = cli(&args, None)?.trim().to_owned();
        let payload = secret.split_once('.').context("token envelope")?.0;
        let claims: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload)?)?;
        Ok(Self {
            secret,
            id: claims["sid"].as_str().context("revocable session")?.into(),
            revoked: false,
        })
    }
    pub fn revoke(&mut self) -> Result<()> {
        cli(&["auth", "session", "revoke", "--", &self.id], None)?;
        self.revoked = true;
        Ok(())
    }
}
impl Drop for Token {
    fn drop(&mut self) {
        if !self.revoked && self.revoke().is_err() {
            eprintln!(
                "temporary session revocation failed; disposable server shutdown invalidates it"
            );
        }
    }
}

fn descriptor_port(base: &Path) -> Result<u16> {
    let descriptor: Value =
        serde_json::from_slice(&fs::read(base.join("userdata/server-runtime.json"))?)?;
    let port = descriptor["port"].as_u64().context("descriptor port")?;
    Ok(u16::try_from(port)?)
}

pub fn connect(token: &str) -> Result<tungstenite::WebSocket<TcpStream>> {
    let port = descriptor_port(Path::new(&std::env::var("T3CODE_HOME")?))?;
    let address = format!("127.0.0.1:{port}").parse()?;
    let stream = TcpStream::connect_timeout(&address, BOUND)?;
    stream.set_read_timeout(Some(BOUND))?;
    stream.set_write_timeout(Some(BOUND))?;
    let mut request =
        format!("ws://127.0.0.1:{port}/ws?orchestrationProtocol=2").into_client_request()?;
    request
        .headers_mut()
        .insert("Authorization", format!("Bearer {token}").parse()?);
    tungstenite::client(request, stream)
        .map(|(socket, _)| socket)
        .map_err(|_| anyhow::anyhow!("T3 WebSocket authorization/negotiation refused"))
}

pub fn rpc(token: &str, tag: &str, payload: Value) -> Result<Value> {
    let exit = rpc_exit(token, tag, payload)?;
    ensure!(exit["_tag"] == "Success", "RPC rejected at {tag}");
    Ok(exit["value"].clone())
}

fn rpc_exit(token: &str, tag: &str, payload: Value) -> Result<Value> {
    let mut socket = connect(token)?;
    socket.send(Message::Text(
        json!({"_tag":"Request","id":"contract","tag":tag,"payload":payload,"headers":[]})
            .to_string()
            .into(),
    ))?;
    let deadline = Instant::now() + BOUND;
    for _ in 0..32 {
        ensure!(Instant::now() < deadline, "RPC deadline: {tag}");
        let frame = socket.read()?;
        let Message::Text(text) = frame else { continue };
        let frame: Value = serde_json::from_str(&text)?;
        let frames = frame.as_array().cloned().unwrap_or_else(|| vec![frame]);
        for frame in frames {
            if frame["_tag"] == "Ping" {
                socket.send(Message::Text(json!({"_tag":"Pong"}).to_string().into()))?;
            } else if frame["_tag"] == "Exit" && frame["requestId"] == "contract" {
                return Ok(frame["exit"].clone());
            }
        }
    }
    bail!("RPC frame bound: {tag}")
}

/// Verifies live wire parity: `orchestration.getThreadProjection.thread` omits
/// shell-only computed fields while `orchestration.getThreadFamily` supplies
/// the live `OrchestrationV2ThreadShell` carrying them.
pub fn verify_projection_and_family_wire_parity(token: &str, id: &str) -> Result<()> {
    let raw_projection = rpc(
        token,
        "orchestration.getThreadProjection",
        json!({"threadId": id}),
    )?;
    let proj_thread = raw_projection["thread"]
        .as_object()
        .context("projection thread object")?;
    for shell_only in [
        "status",
        "pendingBackgroundTasks",
        "blockedOnThreadWait",
        "activityRunStatus",
        "pendingRuntimeRequest",
        "pendingRequestCount",
    ] {
        ensure!(
            !proj_thread.contains_key(shell_only),
            "orchestration.getThreadProjection.thread must omit shell-only field `{shell_only}`"
        );
    }
    let raw_family = rpc(
        token,
        "orchestration.getThreadFamily",
        json!({"threadId": id}),
    )?;
    let family_shell = raw_family["threads"]
        .as_array()
        .context("family threads array")?
        .iter()
        .find(|row| row["id"] == id)
        .context("family response omitted fixture thread shell")?;
    ensure!(
        family_shell["status"].is_string()
            && family_shell["pendingBackgroundTasks"].is_array()
            && family_shell["blockedOnThreadWait"].is_boolean(),
        "orchestration.getThreadFamily shell must expose status, pendingBackgroundTasks, and blockedOnThreadWait"
    );
    Ok(())
}

pub fn observe(adapter: &T3, id: &str) -> Result<Value> {
    let session = SessionRef::parse(&format!("t3:{id}"))?;
    let state = adapter.read_state(&session)?;
    ensure!(
        state.state() == SessionState::Running,
        "preparing must be operational running"
    );
    let now = "2026-11-10T12:00:00Z".parse()?;
    let deferred = adapter.observe_input(&session, "contract deferred input", now)?;
    let queued = adapter.observe_input(&session, "contract queued input", now)?;
    ensure!(
        deferred.state == InputState::Accepted && queued.state == InputState::Accepted,
        "allocation must not prove input entry"
    );
    let listed = adapter.list(&std::env::current_dir()?.join("project"))?;
    let listed_thread = listed
        .iter()
        .find(|thread| thread.session == session)
        .context("project listing omitted the fixture thread")?;
    let project_id = state
        .project_id
        .as_deref()
        .context("show omitted the native project ID")?;
    ensure!(
        listed_thread.project_id.as_deref() == Some(project_id)
            && project_id != std::env::current_dir()?.join("project").to_string_lossy(),
        "scoped listing and show must agree on an opaque project ID"
    );
    ensure!(
        adapter
            .read_state(&SessionRef::parse("t3:contract-missing")?)?
            .state()
            == SessionState::Gone,
        "unknown thread meaning"
    );
    let deferred_run = deferred
        .reference
        .as_deref()
        .context("deferred input has no allocated run")?;
    let queued_run = queued
        .reference
        .as_deref()
        .context("queued input has no allocated run")?;
    ensure!(
        deferred_run != queued_run,
        "independent queued input reused the opening run"
    );
    let inputs = json!({
        "deferred": {"state": input_state(deferred.state), "run": canonical_run(deferred.reference.as_deref(), deferred_run, queued_run)?},
        "queued": {"state": input_state(queued.state), "run": canonical_run(queued.reference.as_deref(), deferred_run, queued_run)?}
    });
    Ok(
        json!({"operational_running":true,"project_listed":true,"unknown_gone":true,
        "title_present":state.title.is_some(),"project_present":state.project_id.is_some(),
        "activity_present":state.activity.is_some(),"provider":state.provider,"model":state.model,
        "settled":state.settled,"worktree_present":state.worktree.is_some(),"branch_present":state.branch.is_some(),"title":state.title,
        "inputs":inputs,"relationships":input_relationships(id,deferred_run,queued_run)?}),
    )
}

fn input_state(state: InputState) -> &'static str {
    match state {
        InputState::Unknown => "unknown",
        InputState::Accepted => "accepted",
        InputState::Consumed => "consumed",
    }
}

fn canonical_run(reference: Option<&str>, deferred: &str, queued: &str) -> Result<Value> {
    match reference {
        None => Ok(Value::Null),
        Some(id) if id == deferred => Ok(json!("deferred-run")),
        Some(id) if id == queued => Ok(json!("queued-run")),
        Some(_) => bail!("input/transcript references an unrelated run"),
    }
}

fn input_database() -> Result<instrukt_core::state_db::rusqlite::Connection> {
    Ok(
        instrukt_core::state_db::rusqlite::Connection::open_with_flags(
            Path::new(&std::env::var("T3CODE_HOME")?).join("userdata/statev2.sqlite"),
            instrukt_core::state_db::rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?,
    )
}

fn input_relationships(thread: &str, deferred: &str, queued: &str) -> Result<Value> {
    let db = input_database()?;
    let mut statement = db.prepare("SELECT m.message_id,m.payload_json,r.payload_json FROM orchestration_v2_projection_messages m LEFT JOIN orchestration_v2_projection_runs r ON r.thread_id=m.thread_id AND r.run_id=json_extract(m.payload_json,'$.runId') WHERE m.thread_id=?1 AND m.role='user' ORDER BY m.rowid")?;
    let rows = statement
        .query_map([thread], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    ensure!(
        rows.len() == 2,
        "persisted input set differs from the two accepted inputs"
    );
    let mut identities = std::collections::BTreeMap::new();
    for (id, message, _) in &rows {
        let message: Value = serde_json::from_str(message)?;
        let label = match message["runId"].as_str() {
            Some(id) if id == deferred => "deferred-input",
            Some(id) if id == queued => "queued-input",
            _ => bail!("persisted input references an unrelated run"),
        };
        identities.insert(id.clone(), json!(label));
    }
    let mut relationships = Vec::new();
    for (_, message, run) in rows {
        let message: Value = serde_json::from_str(&message)?;
        let run: Value = serde_json::from_str(&run)?;
        let message_id = message["id"]
            .as_str()
            .context("persisted message identity")?;
        let opening = run["userMessageId"]
            .as_str()
            .context("persisted opening identity")?;
        let entry = if run["startedAt"].is_null() {
            Value::Null
        } else {
            run["startedAt"]
                .as_str()
                .context("entry timestamp shape")?
                .parse::<jiff::Timestamp>()?;
            json!("<timestamp>")
        };
        relationships.push(json!({
            "message":{"id":identities.get(message_id).context("unrelated persisted message identity")?,"thread":message["threadId"],"role":message["role"],"text":message["text"],"run":canonical_run(message["runId"].as_str(),deferred,queued)?},
            "run":{"id":canonical_run(run["id"].as_str(),deferred,queued)?,"thread":run["threadId"],"opening_input":identities.get(opening).context("unrelated opening input")?,"status":run["status"],"startedAt":entry}
        }));
    }
    Ok(json!(relationships))
}

pub fn readiness() -> Result<Value> {
    let mut token = Token::issue(false)?;
    let config = rpc(&token.secret, "server.getConfig", json!({}))?;
    let providers = config["providers"]
        .as_array()
        .context("native provider array")?;
    token.revoke()?;
    ensure!(
        connect(&token.secret).is_err(),
        "readiness credential revocation did not deny reuse"
    );
    let translated = T3::default().provider_snapshot(&Home::from_env()?)?;
    ensure!(
        providers.len() == translated.providers.len(),
        "readiness lost a provider instance"
    );
    let mut unready = 0;
    for raw in providers {
        let id = raw["instanceId"]
            .as_str()
            .context("native provider identity")?;
        let facts = translated
            .providers
            .iter()
            .find(|facts| facts.instance.as_str() == id)
            .context("translated provider identity")?;
        let explicitly_unready = raw["enabled"] == false
            || raw["installed"] == false
            || matches!(raw["status"].as_str(), Some("disabled" | "error"))
            || raw["auth"]["status"] == "unauthenticated"
            || raw["availability"] == "unavailable"
            || (raw["driver"] == "claudeAgent"
                && raw["status"] == "warning"
                && raw["auth"]["status"] == "unknown");
        if explicitly_unready {
            unready += 1;
            ensure!(
                facts
                    .unavailable_reason
                    .as_ref()
                    .is_some_and(|reason| !reason.is_empty()),
                "readiness promoted an explicitly unready provider to available: {id}"
            );
        }
    }
    ensure!(
        unready > 0,
        "provider-free readiness produced no explicitly unready evidence"
    );
    let mut profiles=translated.providers.iter().map(|facts| json!({
        "instance":facts.instance,"kind":facts.kind,"unavailable":facts.unavailable_reason.is_some(),
        "reason_present":facts.unavailable_reason.as_ref().is_some_and(|reason|!reason.is_empty()),
        "models":facts.models.iter().map(|model|json!({"name":model.name,"aliases":model.aliases})).collect::<Vec<_>>(),
        "usage":facts.usage.iter().map(|window|json!({"id":window.id,"used_percent":window.used_percent,"resets_at":window.resets_at})).collect::<Vec<_>>()
    })).collect::<Vec<_>>();
    profiles.sort_by(|a, b| a["instance"].as_str().cmp(&b["instance"].as_str()));
    Ok(
        json!({"providers":providers,"translated":{"profiles":profiles,"native_picks":translated.native_picks},"explicitly_unready":unready,"revoked_denied":true}),
    )
}

/// Configures, through T3's own settings mutation, a Codex instance with a
/// home setting and a pi instance with a home variable in its instance
/// environment, and requires the adapter to report the homes they name.
pub fn configured_homes(root: &Path) -> Result<Value> {
    let codex_home = root.join("contract-codex-home");
    let pi_home = root.join("contract-pi-home");
    fs::create_dir_all(&codex_home)?;
    fs::create_dir_all(&pi_home)?;
    let mut token = Token::scoped(&["providers:manage"])?;
    for (id, instance) in [
        (
            "contract-codex",
            json!({"driver":"codex","enabled":true,"config":{"homePath":codex_home}}),
        ),
        (
            "contract-pi",
            json!({"driver":"pi","enabled":true,"environment":[{"name":"PI_CODING_AGENT_DIR","value":pi_home,"sensitive":false}]}),
        ),
    ] {
        rpc(
            &token.secret,
            "server.updateSettings",
            json!({"patch":{},"providerInstanceMutation":{"operation":"create","instanceId":id,"instance":instance}}),
        )?;
    }
    token.revoke()?;
    let adapter = T3::default();
    let home = Home::from_env()?;
    let env = instrukt_core::config::Env::from_process();
    let mut configured = Vec::new();
    // T3 hydrates a created instance into its provider snapshot after the
    // mutation returns.
    common::wait_until("configured instances reported", BOUND, || {
        if let Ok(instances) = adapter.configured_agent_runtimes(&home, &env) {
            configured = instances;
        }
        ["contract-codex", "contract-pi"]
            .iter()
            .all(|id| configured.iter().any(|i| i.instance.as_str() == *id))
    });
    let reported = |id: &str| configured.iter().find(|i| i.instance.as_str() == id);
    let codex = reported("contract-codex").context("configured Codex instance")?;
    let pi = reported("contract-pi").context("configured pi instance")?;
    ensure!(
        codex.runtime == "codex" && codex.home.as_deref() == Some(codex_home.as_path()),
        "decoded Codex home differs from its homePath setting"
    );
    ensure!(
        pi.runtime == "pi" && pi.home.as_deref() == Some(pi_home.as_path()),
        "decoded pi home differs from its instance-environment PI_CODING_AGENT_DIR"
    );
    ensure!(
        codex.link_folders.is_empty() && pi.link_folders.is_empty(),
        "an instance without a shadow home reported link folders"
    );
    Ok(json!({"codex_home_decoded":true,"pi_home_decoded":true,"instances":configured.len()}))
}

/// The instance the overlay-link check configures.
const OVERLAY_INSTANCE: &str = "contract-overlay";

/// Whether the overlay instance's provider snapshot carries T3's refusal to
/// create it, once T3 has hydrated the instance after a start.
fn overlay_refused() -> Result<bool> {
    let mut refused = None;
    common::wait_until("overlay instance hydrated", BOUND, || {
        let Ok(mut token) = Token::issue(false) else {
            return false;
        };
        let config = rpc(&token.secret, "server.getConfig", json!({}));
        let _ = token.revoke();
        refused = config.ok().and_then(|config| {
            config["providers"]
                .as_array()?
                .iter()
                .find(|provider| provider["instanceId"] == OVERLAY_INSTANCE)
                .filter(|provider| provider["status"] != "pending")
                .map(|provider| {
                    provider
                        .to_string()
                        .contains("Driver 'codex' failed to create instance")
                })
        });
        refused.is_some()
    });
    refused.context("overlay instance in the provider snapshot")
}

/// `instrukt sync` of the disposable owner of `docs/system/`, through the
/// real binary, against the running T3.
fn sync_docs_owner(root: &Path) -> Result<String> {
    let mut sync = Command::new(env!("CARGO_BIN_EXE_instrukt"));
    sync.current_dir(root.join("docs-owner")).arg("sync");
    let output = process::output(&mut sync, None, BOUND)?;
    ensure!(
        output.status.success(),
        "real instrukt sync failed: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// A Codex instance on an overlay home (A1): T3 materializes the overlay
/// home B for the shared home A; the real sync writes A's file and the link
/// to it in B, the form T3 makes, so T3 creates the instance again without
/// a conflict. A real file in B's place is the control: T3 refuses the
/// instance until a sync replaces it with the link.
pub fn overlay_links(root: &Path) -> Result<Value> {
    let shared = root.join("contract-codex-shared");
    let overlay = root.join("contract-codex-overlay");
    fs::create_dir_all(&shared)?;
    let base = std::env::var("T3CODE_HOME")?;
    let descriptor = Path::new(&base).join("userdata/server-runtime.json");
    let mut stale: Value = {
        let _server = Server::start(root)?;
        let mut token = Token::scoped(&["providers:manage"])?;
        rpc(
            &token.secret,
            "server.updateSettings",
            json!({"patch":{},"providerInstanceMutation":{"operation":"create","instanceId":OVERLAY_INSTANCE,"instance":{"driver":"codex","enabled":true,"config":{"setupMode":"existing","homePath":shared,"shadowHomePath":overlay}}}}),
        )?;
        token.revoke()?;
        common::wait_until("T3 materializes the overlay home", BOUND, || {
            overlay.is_dir()
        });
        sync_docs_owner(root)?;
        serde_json::from_slice(&fs::read(&descriptor)?)?
    };
    let link = overlay.join("AGENTS.md");
    let file = shared.join("AGENTS.md");
    ensure!(file.is_file(), "the sync wrote no file in the shared home");
    ensure!(
        fs::symlink_metadata(&link)?.file_type().is_symlink() && fs::read_link(&link)? == file,
        "the sync made no link to the shared file in the overlay home"
    );
    // Reproduce the prior server's descriptor remaining visible across restart.
    stale["port"] = json!(1);
    fs::write(&descriptor, stale.to_string())?;
    {
        let _server = Server::start(root)?;
        ensure!(
            descriptor_port(Path::new(&base))? != 1,
            "restart accepted the stale descriptor"
        );
        ensure!(
            !overlay_refused()?,
            "T3 refused the overlay instance over instrukt's link"
        );
        ensure!(
            fs::canonicalize(&link)? == fs::canonicalize(&file)?,
            "the overlay's AGENTS.md no longer resolves to the shared file"
        );
    }
    // Control: a real file in the link's place makes T3 refuse the instance.
    fs::remove_file(&link)?;
    fs::write(&link, "a file of the user's\n")?;
    {
        let _server = Server::start(root)?;
        ensure!(
            overlay_refused()?,
            "T3 created the overlay instance over a conflicting file: the check sees no conflict"
        );
        sync_docs_owner(root)?;
    }
    ensure!(
        fs::symlink_metadata(&link)?.file_type().is_symlink(),
        "the sync left the conflicting file in place"
    );
    {
        let _server = Server::start(root)?;
        ensure!(
            !overlay_refused()?,
            "T3 still refused the overlay instance after the sync linked it"
        );
    }
    // A home named relative to T3's own working directory, which T3 does
    // not report: the real sync names the instance and writes nothing for
    // it, least of all under the repository it runs in.
    {
        let _server = Server::start(root)?;
        let mut token = Token::scoped(&["providers:manage"])?;
        rpc(
            &token.secret,
            "server.updateSettings",
            json!({"patch":{},"providerInstanceMutation":{"operation":"create","instanceId":"contract-relative","instance":{"driver":"codex","enabled":true,"config":{"homePath":"contract-codex-relative"}}}}),
        )?;
        token.revoke()?;
        let mut synced = String::new();
        common::wait_until("the relative home named by the sync", BOUND, || {
            synced = sync_docs_owner(root).unwrap_or_default();
            synced.contains("`contract-relative`")
        });
        let owner = root.join("docs-owner");
        ensure!(
            !owner.join("AGENTS.md").exists() && !owner.join("contract-codex-relative").exists(),
            "the sync wrote a relative home under the repository it runs in"
        );
    }
    Ok(
        json!({"link_made":true,"created_over_link":true,"control_refused":true,"repaired_by_sync":true,"relative_home_written_nowhere":true}),
    )
}

/// Source-grounded steering data is a fixture control, not live provider execution.
pub fn fake_steering(adapter: &T3, root: &Path) -> Result<Value> {
    let path = root.join("t3-state/contract-thread.json");
    let mut thread: Value = serde_json::from_slice(&fs::read(&path)?)?;
    let run = thread["messages"][0]["runId"].clone();
    thread["status"] = json!("running");
    thread["messages"]
        .as_array_mut()
        .context("fixture messages")?
        .push(json!({"role":"user","text":"contract steering input","runId":run}));
    fs::write(path, thread.to_string())?;
    let session = SessionRef::parse("t3:contract-thread")?;
    let now = "2026-11-10T12:00:00Z".parse()?;
    ensure!(
        adapter
            .observe_input(&session, "contract queued input", now)?
            .state
            == InputState::Accepted,
        "unrelated steering invalidated queued input recovery"
    );
    ensure!(
        adapter
            .observe_input(&session, "contract steering input", now)?
            .state
            == InputState::Accepted,
        "an earlier run start proved later steering entry"
    );
    ensure!(
        adapter
            .observe_input(&session, "contract deferred input", now)?
            .state
            == InputState::Consumed,
        "opening input lost its own entry evidence"
    );
    Ok(
        json!({"opening_entered":true,"queued_accepted":true,"unproved_steering_accepted":true,"provenance":"synthetic fixture from v0.1.8 steering producer; no provider executed"}),
    )
}

/// Exercise the production WebSocket adapter against a deferred opening
/// input. The runtime can accept and queue work without entering a provider.
pub fn websocket_dispatch(adapter: &T3, id: &str) -> Result<Value> {
    let session = SessionRef::parse(&format!("t3:{id}"))?;
    let command = "contract-websocket";
    let text = "contract WebSocket queued input";
    for _ in 0..2 {
        adapter.dispatch_send(&session, command, text, &[], &mut || Ok(()))?;
    }
    let observation = adapter.observe_input(&session, text, "2026-11-10T12:00:00Z".parse()?)?;
    ensure!(
        observation.state == InputState::Accepted,
        "WebSocket input must be queued"
    );
    let db = instrukt_core::state_db::rusqlite::Connection::open_with_flags(
        Path::new(&std::env::var("T3CODE_HOME")?).join("userdata/statev2.sqlite"),
        instrukt_core::state_db::rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let count: u32 = db.query_row(
        "SELECT count(*) FROM orchestration_v2_projection_messages
         WHERE thread_id=?1 AND role='user' AND json_extract(payload_json,'$.text')=?2",
        instrukt_core::state_db::rusqlite::params![id, text],
        |row| row.get(0),
    )?;
    ensure!(count == 1, "WebSocket replay created a second input");

    let mut token = Token::scoped(&["orchestration:operate"])?;
    for field in ["createdBy", "creationSource"] {
        let mut malformed = json!({
            "type":"message.dispatch", "commandId":"contract-malformed", "threadId":id,
            "messageId":"contract-malformed", "text":"malformed", "attachments":[],
            "createdBy":"agent", "creationSource":"mcp", "dispatchMode":{"type":"queue_after_active"}
        });
        malformed.as_object_mut().unwrap().remove(field);
        let exit = rpc_exit(&token.secret, "orchestration.dispatchCommand", malformed)
            .with_context(|| format!("no RPC rejection for missing {field}"))?;
        // T3's RPC decoder uses a Die cause for a schema error.
        // Require its missing-key response for this specific field.
        let missing = format!("Missing key\n  at [{field:?}]");
        ensure!(
            exit == json!({"_tag":"Failure","cause":[{"_tag":"Die","defect":missing}]}),
            "expected explicit RPC rejection for missing {field}: {exit}"
        );
    }
    token.revoke()?;
    Ok(json!({"queued":true,"inputs_after_replay":count,"missing_provenance_rejected":true}))
}

fn list_pending_attachments(root: &Path) -> Result<std::collections::BTreeSet<String>> {
    let mut names = std::collections::BTreeSet::new();
    let real_dir = Path::new(&std::env::var("T3CODE_HOME")?).join("userdata/attachments");
    if real_dir.is_dir() {
        for entry in fs::read_dir(&real_dir)? {
            let name = entry?.file_name().to_string_lossy().into_owned();
            if name.starts_with("pending-") {
                names.insert(name);
            }
        }
    }
    let fake_dir = root.join("t3-readiness/pending-attachments");
    if fake_dir.is_dir() {
        for entry in fs::read_dir(&fake_dir)? {
            let name = entry?.file_name().to_string_lossy().into_owned();
            if name.starts_with("pending-") {
                names.insert(name);
            }
        }
    }
    Ok(names)
}

fn stage_foreign_pending_upload(token: &str) -> Result<String> {
    let port = descriptor_port(Path::new(&std::env::var("T3CODE_HOME")?))?;
    let bytes = b"FOREIGN-PENDING-UPLOAD";
    let created = rpc(
        token,
        "attachments.createUploadUrl",
        json!({
            "type": "file",
            "name": "foreign.txt",
            "mimeType": "text/plain",
            "sizeBytes": bytes.len(),
        }),
    )?;
    let attachment_id = created["attachmentId"]
        .as_str()
        .context("foreign attachmentId")?
        .to_owned();
    let relative_url = created["relativeUrl"]
        .as_str()
        .context("foreign relativeUrl")?;
    let client = instrukt_outside::http::build_client(&instrukt_outside::http::ClientConfig {
        request_timeout: BOUND,
        follow_redirects: false,
        ..Default::default()
    })?;
    let url = format!("http://127.0.0.1:{port}{relative_url}");
    let bearer = format!("Bearer {token}");
    let status = instrukt_outside::runtime::block_on(async {
        client
            .post(&url)
            .header(reqwest::header::AUTHORIZATION, bearer.as_str())
            .header(reqwest::header::CONTENT_TYPE, "text/plain")
            .header(reqwest::header::CONTENT_LENGTH, bytes.len())
            .body(bytes.to_vec())
            .send()
            .await
            .map(|response| response.status())
    })??;
    ensure!(
        status == reqwest::StatusCode::NO_CONTENT,
        "staging foreign pending upload returned HTTP {status}"
    );
    Ok(attachment_id)
}

fn read_claimed_attachment_bytes(root: &Path, thread_id: &str, att_id: &str) -> Result<Vec<u8>> {
    let fake_path = root
        .join("t3-state/attachments")
        .join(thread_id)
        .join(att_id);
    if fake_path.is_file() {
        return Ok(fs::read(fake_path)?);
    }
    let real_dir = Path::new(&std::env::var("T3CODE_HOME")?).join("userdata/attachments");
    if real_dir.is_dir() {
        let prefix = format!("{att_id}.");
        for entry in fs::read_dir(&real_dir)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == att_id || name.starts_with(&prefix) {
                return Ok(fs::read(entry.path())?);
            }
        }
    }
    bail!("claimed attachment {att_id} for thread {thread_id} not found on disk")
}

/// Exercise turn-file upload, claim, pending-upload deletion limited to issued
/// uploads, idempotent replay, and pre-send declared-limit refusal through the
/// real `T3` adapter on both launch and dispatch against pinned T3 and fake T3.
pub fn turn_files_contract(adapter: &T3, root: &Path, project: &str, id: &str) -> Result<Value> {
    use std::sync::Arc;

    // Stage one unrelated pending upload before running any adapter operation
    // so every delete check proves only uploads issued by that operation were removed.
    let mut foreign_token = Token::scoped(&["orchestration:operate"])?;
    let foreign_id = stage_foreign_pending_upload(&foreign_token.secret)?;
    let foreign_pending = list_pending_attachments(root)?;
    ensure!(
        !foreign_pending.is_empty()
            && foreign_pending
                .iter()
                .all(|name| name == &foreign_id || name.starts_with(&format!("{foreign_id}."))),
        "foreign pending upload `{foreign_id}` not isolated in pending store: {foreign_pending:?}"
    );

    let db = instrukt_core::state_db::rusqlite::Connection::open_with_flags(
        Path::new(&std::env::var("T3CODE_HOME")?).join("userdata/statev2.sqlite"),
        instrukt_core::state_db::rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;

    // 1. Launch with files: upload -> claim on opening message -> delete only
    //    launch's uploads, then replay with identical commandId without double-claiming.
    let launch_thread = "contract-turn-files-launch";
    let launch_text = "contract launch turn files input";
    let launch_payload_bytes = b"%PDF-1.7-LAUNCH-BYTES";
    let launch_files = vec![TurnFile {
        name: "opening.pdf".into(),
        media_type: "application/pdf".into(),
        bytes: Arc::from(launch_payload_bytes.as_slice()),
    }];
    let ok_launch_req = RuntimeStart {
        place: None,
        key: "instrukt:contract:turn-files-launch".into(),
        checkout: root.join("project"),
        worktree: None,
        brief: launch_text.into(),
        title: "Contract Turn Files Launch".into(),
        selection: Some(instrukt_core::config::AgentSelection {
            profile: instrukt_core::ids::ProfileName::parse("default")?,
            kind: instrukt_core::config::HarnessKind::Codex,
            instance: instrukt_core::ids::ProviderInstanceId::parse("codex")?,
            model: "default".into(),
            effort: None,
            options: std::collections::BTreeMap::new(),
        }),
        selection_evidence: None,
        launch_modes: Some(instrukt_runtime::ResolvedLaunchModes {
            runtime: instrukt_runtime::LaunchRuntimeMode::ApprovalRequired,
            interaction: instrukt_runtime::LaunchInteractionMode::Default,
            source: "contract".into(),
        }),
        native_launch: Some(NativeLaunch {
            project_id: project.to_owned(),
            thread_id: launch_thread.into(),
            command_id: "contract-turn-files-launch-cmd".into(),
            existing_worktree: Some(root.join("project")),
        }),
        candidates: None,
    };
    for _ in 0..2 {
        let created = adapter.create_thread(&ok_launch_req, &launch_files)?;
        ensure!(
            created == SessionRef::parse(&format!("t3:{launch_thread}"))?,
            "create_thread with files returned unexpected session: {created}"
        );
    }
    ensure!(
        list_pending_attachments(root)? == foreign_pending,
        "launch cleanup must delete only its own uploads and preserve unrelated pending upload `{foreign_id}`"
    );
    let mut launch_stmt = db.prepare(
        "SELECT payload_json FROM orchestration_v2_projection_messages
         WHERE thread_id=?1 AND role='user' AND json_extract(payload_json,'$.text')=?2",
    )?;
    let launch_rows: Vec<String> = launch_stmt
        .query_map(
            instrukt_core::state_db::rusqlite::params![launch_thread, launch_text],
            |row| row.get(0),
        )?
        .collect::<Result<_, _>>()?;
    ensure!(
        launch_rows.len() == 1,
        "launch turn-files replay must leave exactly 1 message row, got {}",
        launch_rows.len()
    );
    let launch_msg: Value = serde_json::from_str(&launch_rows[0])?;
    let launch_claimed = launch_msg["attachments"]
        .as_array()
        .context("projected launch message missing attachments array")?;
    ensure!(
        launch_claimed.len() == 1,
        "expected exactly 1 claimed launch attachment after replay, got {}",
        launch_claimed.len()
    );
    let launch_att = &launch_claimed[0];
    ensure!(
        launch_att["name"] == "opening.pdf"
            && launch_att["mimeType"] == "application/pdf"
            && launch_att["sizeBytes"] == launch_payload_bytes.len(),
        "claimed launch attachment metadata mismatch: {launch_att}"
    );
    let launch_att_id = launch_att["id"]
        .as_str()
        .context("claimed launch attachment id")?;
    let launch_stored = read_claimed_attachment_bytes(root, launch_thread, launch_att_id)?;
    ensure!(
        launch_stored == launch_payload_bytes,
        "claimed launch attachment bytes altered on disk"
    );

    // 2. Dispatch with files: upload -> claim -> delete only dispatch's uploads
    //    on first delivery, then replay with identical commandId without double-claiming.
    let session = SessionRef::parse(&format!("t3:{id}"))?;
    let command = "contract-turn-files-dispatch";
    let text = "contract turn files input";
    let payload_bytes = b"%PDF-1.7-CONTRACT-BYTES";
    let files = vec![TurnFile {
        name: "brief.pdf".into(),
        media_type: "application/pdf".into(),
        bytes: Arc::from(payload_bytes.as_slice()),
    }];
    for _ in 0..2 {
        adapter.dispatch_send(&session, command, text, &files, &mut || Ok(()))?;
    }
    ensure!(
        list_pending_attachments(root)? == foreign_pending,
        "dispatch cleanup must delete only its own uploads and preserve unrelated pending upload `{foreign_id}`"
    );

    let mut stmt = db.prepare(
        "SELECT payload_json FROM orchestration_v2_projection_messages
         WHERE thread_id=?1 AND role='user' AND json_extract(payload_json,'$.text')=?2",
    )?;
    let rows: Vec<String> = stmt
        .query_map(
            instrukt_core::state_db::rusqlite::params![id, text],
            |row| row.get(0),
        )?
        .collect::<Result<_, _>>()?;
    ensure!(
        rows.len() == 1,
        "turn-files replay must leave exactly 1 message row, got {}",
        rows.len()
    );
    let msg: Value = serde_json::from_str(&rows[0])?;
    let claimed = msg["attachments"]
        .as_array()
        .context("projected message missing attachments array")?;
    ensure!(
        claimed.len() == 1,
        "expected exactly 1 claimed attachment after replay, got {}",
        claimed.len()
    );
    let att = &claimed[0];
    ensure!(
        att["name"] == "brief.pdf"
            && att["mimeType"] == "application/pdf"
            && att["sizeBytes"] == payload_bytes.len(),
        "claimed attachment metadata mismatch: {att}"
    );
    let att_id = att["id"].as_str().context("claimed attachment id")?;
    let stored = read_claimed_attachment_bytes(root, id, att_id)?;
    ensure!(
        stored == payload_bytes,
        "claimed attachment bytes altered on disk"
    );

    // 3. Declared-limit refusal BEFORE sending: two 45 MiB PNGs (90 MiB > 80 MiB image cap)
    //    must fail permanently in both `T3::dispatch_send` and `T3::create_thread` before
    //    `before_write`, before any upload, leaving foreign pending upload intact and zero receipts.
    let forty_five_mib: Arc<[u8]> = Arc::from(vec![0x89u8; 45 * 1024 * 1024]);
    let over_limit = vec![
        TurnFile {
            name: "first.png".into(),
            media_type: "image/png".into(),
            bytes: Arc::clone(&forty_five_mib),
        },
        TurnFile {
            name: "second.png".into(),
            media_type: "image/png".into(),
            bytes: Arc::clone(&forty_five_mib),
        },
    ];
    let over_cmd = "contract-over-image-limit";
    let mut before_write_called = false;
    let dispatch_err = adapter
        .dispatch_send(
            &session,
            over_cmd,
            "should refuse",
            &over_limit,
            &mut || {
                before_write_called = true;
                Ok(())
            },
        )
        .expect_err("over-80-MiB PNG batch must be refused pre-send on dispatch_send");
    ensure!(
        !before_write_called,
        "before_write callback must not run on pre-send limit refusal"
    );
    ensure!(
        matches!(
            dispatch_err,
            DispatchError::BeforeFrame(RuntimeError::Refused(_))
        ),
        "expected BeforeFrame(Refused), got: {dispatch_err:?}"
    );

    let launch_cmd = "contract-over-image-limit-launch-cmd";
    let launch_req = RuntimeStart {
        place: None,
        key: "instrukt:contract:over-limit".into(),
        checkout: root.join("project"),
        worktree: None,
        brief: "should refuse launch".into(),
        title: "Over Limit Launch".into(),
        selection: Some(instrukt_core::config::AgentSelection {
            profile: instrukt_core::ids::ProfileName::parse("default")?,
            kind: instrukt_core::config::HarnessKind::Codex,
            instance: instrukt_core::ids::ProviderInstanceId::parse("codex")?,
            model: "default".into(),
            effort: None,
            options: std::collections::BTreeMap::new(),
        }),
        selection_evidence: None,
        launch_modes: Some(instrukt_runtime::ResolvedLaunchModes {
            runtime: instrukt_runtime::LaunchRuntimeMode::ApprovalRequired,
            interaction: instrukt_runtime::LaunchInteractionMode::Default,
            source: "contract".into(),
        }),
        native_launch: Some(NativeLaunch {
            project_id: project.to_owned(),
            thread_id: "contract-over-image-limit-thread".into(),
            command_id: launch_cmd.into(),
            existing_worktree: None,
        }),
        candidates: None,
    };
    let launch_err = adapter
        .create_thread(&launch_req, &over_limit)
        .expect_err("over-80-MiB PNG batch must be refused pre-send on create_thread");
    ensure!(
        matches!(launch_err, RuntimeError::Refused(_)),
        "expected RuntimeError::Refused on create_thread, got: {launch_err:?}"
    );

    ensure!(
        list_pending_attachments(root)? == foreign_pending,
        "pre-send refusal must leave only the unrelated foreign pending upload"
    );
    let receipt_count: u32 = db.query_row(
        "SELECT count(*) FROM orchestration_command_receipts WHERE command_id IN (?1, ?2)",
        instrukt_core::state_db::rusqlite::params![over_cmd, launch_cmd],
        |row| row.get(0),
    )?;
    ensure!(
        receipt_count == 0,
        "pre-send refusal must create zero command receipts on server"
    );
    let fake_receipts = root.join("t3-state/dispatch-receipts.sqlite");
    if fake_receipts.is_file() {
        let fdb = instrukt_core::state_db::rusqlite::Connection::open_with_flags(
            &fake_receipts,
            instrukt_core::state_db::rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        let fake_count: u32 = fdb.query_row(
            "SELECT count(*) FROM command_receipts WHERE command_id IN (?1, ?2)",
            instrukt_core::state_db::rusqlite::params![over_cmd, launch_cmd],
            |row| row.get(0),
        )?;
        ensure!(
            fake_count == 0,
            "pre-send refusal must create zero fake dispatch receipts"
        );
    }

    // 4. Clean up the staged foreign pending upload and confirm the pending store is empty.
    rpc(
        &foreign_token.secret,
        "attachments.delete",
        json!({ "attachmentId": foreign_id }),
    )?;
    foreign_token.revoke()?;
    ensure!(
        list_pending_attachments(root)?.is_empty(),
        "deleting the foreign pending upload must empty the pending store"
    );

    Ok(json!({
        "launch_claimed_count_after_replay": launch_claimed.len(),
        "launch_claimed_bytes_match": true,
        "dispatch_claimed_count_after_replay": claimed.len(),
        "dispatch_claimed_bytes_match": true,
        "foreign_pending_preserved": true,
        "pending_after_foreign_delete": 0,
        "dispatch_over_limit_refused_pre_send": true,
        "launch_over_limit_refused_pre_send": true,
        "zero_receipts_on_refusal": true,
    }))
}

/// The thread the production purge contract removes.
pub const RETENTION_THREAD: &str = "contract-retention";
pub const RETENTION_SIDE: &str = "contract-retention-side";
pub const RETENTION_FORK: &str = "contract-retention-fork";
pub const RETENTION_EXTERNAL: &str = "contract-retention-external";

/// Management commands create finished provider-free native content, a side
/// chat and a fork. An unsupported realization keeps the basic live fixture.
fn retention_fixture(token: &str, project: &str, root: &Path) -> Result<()> {
    rpc(
        token,
        "orchestration.dispatchCommand",
        json!({"type":"thread.create","commandId":"contract-retention-create","threadId":RETENTION_THREAD,"projectId":project,"title":"contract retention","modelSelection":{"instanceId":"codex","model":"default"},"runtimeMode":"approval-required","interactionMode":"default","createdBy":"user","creationSource":"web","branch":null,"worktreePath":null}),
    )?;
    rpc(
        token,
        "orchestration.dispatchCommand",
        json!({"type":"thread.settle","commandId":"contract-retention-settle","threadId":RETENTION_THREAD}),
    )?;
    let visited = jiff::Timestamp::now()
        .strftime("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string();
    rpc(
        token,
        "orchestration.dispatchCommand",
        json!({"type":"thread.visit","commandId":"contract-retention-visit","threadId":RETENTION_THREAD,"visitedAt":visited,"opened":true}),
    )?;
    let adapter = T3::default();
    if matches!(
        adapter.purge_capability()?.observe(
            &SessionRef::parse(&format!("t3:{RETENTION_THREAD}"))?,
            jiff::Timestamp::now()
        )?,
        instrukt_runtime::purge::PurgeObservation::Unsupported(_)
    ) {
        return Ok(());
    }
    rpc(
        token,
        "orchestration.dispatchCommand",
        json!({"type":"thread.create","commandId":"contract-external-create","threadId":RETENTION_EXTERNAL,"projectId":project,"title":"external deletion","modelSelection":{"instanceId":"codex","model":"default"},"runtimeMode":"approval-required","interactionMode":"default","createdBy":"user","creationSource":"web","branch":null,"worktreePath":null}),
    )?;
    // A prepared, then interrupted input supplies durable native message/run rows
    // and a forkable source without entering a provider.
    rpc(
        token,
        "orchestration.dispatchCommand",
        json!({
            "type":"message.dispatch","commandId":"contract-retention-input",
            "threadId":RETENTION_THREAD,"messageId":"contract-retention-message",
            "text":"Retained native dialogue before content cleanup.","attachments":[],
            "createdBy":"user","creationSource":"web","dispatchMode":{"type":"defer_start"}
        }),
    )?;
    let run: String = input_database()?.query_row(
        "SELECT run_id FROM orchestration_v2_projection_runs WHERE thread_id=?1 AND status='preparing'",
        [RETENTION_THREAD], |row| row.get(0),
    )?;
    rpc(
        token,
        "orchestration.dispatchCommand",
        json!({
            "type":"run.interrupt","commandId":"contract-retention-interrupt",
            "threadId":RETENTION_THREAD,"runId":run,"holdQueue":true
        }),
    )?;
    for (id, side) in [(RETENTION_SIDE, true), (RETENTION_FORK, false)] {
        rpc(
            token,
            "orchestration.dispatchCommand",
            json!({
                "type":"thread.fork","commandId":format!("create-{id}"),
                "sourceThreadId":RETENTION_THREAD,"targetThreadId":id,
                "sourcePoint":{"type":"run","runId":run},"sideChat":side,
                "createdBy":"user","creationSource":"web"
            }),
        )?;
    }
    for id in [RETENTION_THREAD, RETENTION_SIDE, RETENTION_FORK] {
        rpc(
            token,
            "orchestration.dispatchCommand",
            json!({
                "type":"thread.settle","commandId":format!("finish-{id}"),"threadId":id
            }),
        )?;
    }
    let database = input_database()?;
    let mut counts = serde_json::Map::new();
    for table in [
        "orchestration_v2_projection_messages",
        "orchestration_v2_projection_runs",
        "orchestration_v2_projection_turn_items",
    ] {
        let count: i64 = database.query_row(
            &format!("SELECT count(*) FROM {table} WHERE thread_id=?1"),
            [RETENTION_THREAD],
            |row| row.get(0),
        )?;
        ensure!(count > 0, "native fixture did not populate {table}");
        counts.insert(table.to_owned(), json!(count));
    }
    let file = root.join("release.json");
    let mut evidence: Value = serde_json::from_slice(&fs::read(&file)?)?;
    evidence["purge_fixture_rows_before"] = json!(counts);
    fs::write(file, serde_json::to_vec_pretty(&evidence)?)?;
    Ok(())
}

/// Production purge admission, native receipt replay, attribution and cleanup.
pub fn retention(checkout: &Path) -> Result<Value> {
    use instrukt_runtime::purge::{
        Cleanup, LossKind, PurgeCleanup, PurgeCommandId, PurgeInventory, PurgeObservation,
        PurgeOutcome,
    };
    let adapter = T3::default();
    let purge = adapter.purge_capability()?;
    let session = SessionRef::parse(&format!("t3:{RETENTION_THREAD}"))?;
    let inventory = purge.inventory(checkout)?;
    if let PurgeInventory::Unsupported(reason) = inventory {
        return Ok(json!({"purge_qualified":false,"unsupported":reason}));
    }
    let PurgeInventory::Threads(inventory) = inventory else {
        bail!("missing purge inventory");
    };
    ensure!(
        inventory
            .iter()
            .any(|thread| thread.session == session && thread.present),
        "purge inventory omitted the fixture root"
    );
    let PurgeObservation::Observed(loss) = purge.observe(&session, jiff::Timestamp::now())? else {
        bail!("production purge observation was not admitted");
    };
    ensure!(
        loss.members.len() == 2
            && loss
                .members
                .iter()
                .any(|member| member.session.id.as_str() == RETENTION_SIDE),
        "native loss set omitted the side-chat cascade"
    );
    ensure!(
        loss.members.iter().all(|member| member.quiet == Some(true)
            && member.pinned == Some(false)
            && member.finished_at.is_some()),
        "fixture is not finished, quiet and unpinned"
    );
    let stale_id = PurgeCommandId::derive(&loss)?;
    let mut controls = Token::scoped(&["orchestration:operate"])?;
    rpc(
        &controls.secret,
        "orchestration.dispatchCommand",
        json!({
            "type":"thread.visit","commandId":"contract-purge-late-visit","threadId":RETENTION_THREAD,
            "visitedAt":jiff::Timestamp::now().to_string(),"opened":true
        }),
    )?;
    ensure!(
        purge.submit(&loss, &stale_id, jiff::Timestamp::now())? == PurgeOutcome::Changed,
        "changed native activity was deleted through stale observation"
    );
    let PurgeObservation::Observed(visited) = purge.observe(&session, jiff::Timestamp::now())?
    else {
        bail!("visited root is not observable");
    };
    let visited_id = PurgeCommandId::derive(&visited)?;
    ensure!(
        visited_id != stale_id,
        "changed activity retained an earlier command identity"
    );
    rpc(
        &controls.secret,
        "orchestration.dispatchCommand",
        json!({"type":"thread.pin","commandId":"contract-purge-pin","threadId":RETENTION_THREAD}),
    )?;
    let PurgeObservation::Observed(pinned) = purge.observe(&session, jiff::Timestamp::now())?
    else {
        bail!("pinned root is not observable");
    };
    ensure!(
        pinned
            .members
            .iter()
            .any(|member| member.session == session && member.pinned == Some(true)),
        "native pin was not observed"
    );
    ensure!(
        purge.submit(&visited, &visited_id, jiff::Timestamp::now())? == PurgeOutcome::Changed,
        "a loss set pinned after observation was submitted"
    );
    rpc(
        &controls.secret,
        "orchestration.dispatchCommand",
        json!({"type":"thread.settle","commandId":"contract-purge-unpin-and-settle","threadId":RETENTION_THREAD}),
    )?;
    ensure!(
        input_database()?.query_row(
            "SELECT count(*) FROM orchestration_command_receipts WHERE command_id IN (?1,?2)",
            [stale_id.as_str(), visited_id.as_str()],
            |row| row.get::<_, i64>(0)
        )? == 0,
        "a refused native effect acquired a receipt"
    );
    let PurgeObservation::Observed(before_rejection) =
        purge.observe(&session, jiff::Timestamp::now())?
    else {
        bail!("current loss set is unavailable");
    };
    let rejected_id = PurgeCommandId::derive(&before_rejection)?;
    // T3's rejected-identity replay precedes target checks. A management
    // deletion of a missing target supplies that receipt without changing this root.
    let rejected = rpc(
        &controls.secret,
        "orchestration.dispatchCommand",
        json!({"type":"thread.delete","commandId":rejected_id.as_str(),"threadId":"contract-missing-purge-root"}),
    );
    ensure!(
        rejected.is_err(),
        "missing-target deletion unexpectedly succeeded"
    );
    let rejection_receipts: i64 = input_database()?.query_row("SELECT count(*) FROM orchestration_command_receipts WHERE command_id=?1 AND status='rejected'", [rejected_id.as_str()], |row| row.get(0))?;
    let rejected_replay = if rejection_receipts == 1 {
        ensure!(
            purge.submit(&before_rejection, &rejected_id, jiff::Timestamp::now())?
                == PurgeOutcome::Rejected,
            "held rejection did not replay through submit"
        );
        let restarted = T3::default();
        ensure!(
            restarted.purge_capability()?.submit(
                &before_rejection,
                &PurgeCommandId::derive(&before_rejection)?,
                jiff::Timestamp::now()
            )? == PurgeOutcome::Rejected,
            "held rejection was lost across restart"
        );
        ensure!(
            matches!(
                purge.observe(&session, jiff::Timestamp::now())?,
                PurgeObservation::Observed(_)
            ),
            "rejected root was deleted"
        );
        ensure!(
            input_database()?.query_row(
                "SELECT count(*) FROM orchestration_events WHERE command_id=?1",
                [rejected_id.as_str()],
                |row| row.get::<_, i64>(0)
            )? == 0,
            "rejection emitted deletion events"
        );
        ensure!(
            input_database()?.query_row(
                "SELECT count(*) FROM orchestration_command_receipts WHERE command_id=?1",
                [rejected_id.as_str()],
                |row| row.get::<_, i64>(0)
            )? == 1,
            "rejection replay created a second receipt"
        );
        true
    } else {
        false
    };
    rpc(
        &controls.secret,
        "orchestration.dispatchCommand",
        json!({"type":"thread.visit","commandId":"contract-after-rejection-visit","threadId":RETENTION_THREAD,"visitedAt":jiff::Timestamp::now().to_string(),"opened":true}),
    )?;
    controls.revoke()?;
    let PurgeObservation::Observed(current) = purge.observe(&session, jiff::Timestamp::now())?
    else {
        bail!("changed loss set is unavailable");
    };
    let command = PurgeCommandId::derive(&current)?;
    ensure!(
        command != rejected_id,
        "changed observation replayed a held rejection"
    );
    ensure!(
        input_database()?.query_row(
            "SELECT count(*) FROM orchestration_v2_projection_messages WHERE thread_id=?1",
            [RETENTION_THREAD],
            |row| row.get::<_, i64>(0)
        )? > 0,
        "purge fixture has no native message content"
    );
    let submitted = purge.submit(&current, &command, jiff::Timestamp::now())?;
    ensure!(
        !matches!(
            submitted,
            PurgeOutcome::Unsupported { .. }
                | PurgeOutcome::Changed
                | PurgeOutcome::Rejected
                | PurgeOutcome::Unsubmitted
        ),
        "admitted purge did not submit: {submitted:?}"
    );
    let initially_in_progress = matches!(submitted, PurgeOutcome::Deleted(ref deletion) if deletion.cleanup == Cleanup::InProgress);
    let PurgeCleanup::Observed(initial_cleanup) = purge.outstanding(64)? else {
        bail!("cleanup read unsupported");
    };
    ensure!(
        initial_cleanup.complete,
        "small cleanup fixture was incomplete"
    );
    let saw_in_progress = initially_in_progress
        || initial_cleanup
            .in_progress
            .iter()
            .any(|deletion| deletion.command == command);
    common::wait_until("deleted source is held for its live fork", BOUND, || {
        matches!(purge.observe(&session, jiff::Timestamp::now()).expect("deleted-target observation"),
            PurgeObservation::Deleted(ref deletion) if deletion.cleanup == Cleanup::Held)
    });
    let PurgeCleanup::Observed(held) = purge.outstanding(64)? else {
        bail!("held cleanup read unsupported");
    };
    ensure!(
        held.complete
            && held.in_progress.is_empty()
            && held.held.count == 1
            && held.failed.count == 0
            && held
                .held
                .sample
                .iter()
                .any(|deletion| deletion.command == command),
        "dependency-held cleanup was not classified separately"
    );
    let restarted = T3::default();
    let restarted_purge = restarted.purge_capability()?;
    let derived_again = PurgeCommandId::derive(&current)?;
    let PurgeObservation::Deleted(attributed) =
        restarted_purge.observe(&session, jiff::Timestamp::now())?
    else {
        bail!("restart lost native deletion attribution");
    };
    ensure!(
        attributed.command == derived_again
            && attributed.command == command
            && attributed.root == session,
        "restart derived a different command identity"
    );
    let affected = attributed
        .affected
        .iter()
        .cloned()
        .collect::<std::collections::BTreeSet<_>>();
    ensure!(
        affected
            == current
                .members
                .iter()
                .filter(|member| member.kind == LossKind::ThreadDeletion)
                .map(|member| member.session.clone())
                .collect(),
        "native command attribution omitted cascaded members"
    );
    ensure!(
        restarted_purge.submit(&current, &derived_again, jiff::Timestamp::now())?
            == PurgeOutcome::Changed,
        "accepted deletion was resubmitted after restart"
    );
    let fork = SessionRef::parse(&format!("t3:{RETENTION_FORK}"))?;
    let PurgeObservation::Observed(released) = purge.observe(&fork, jiff::Timestamp::now())? else {
        bail!("last live fork is not observable");
    };
    ensure!(released.members.len() == 2 && released.members.iter().any(|member| member.session == session && member.kind == LossKind::ReleasedContent), "last live fork omitted its deleted source from the loss set");
    purge.submit(
        &released,
        &PurgeCommandId::derive(&released)?,
        jiff::Timestamp::now(),
    )?;
    common::wait_until(
        "last fork releases its source content",
        BOUND,
        || matches!(purge.observe(&session, jiff::Timestamp::now()).expect("source cleanup"), PurgeObservation::Deleted(ref deletion) if deletion.cleanup == Cleanup::Completed),
    );
    let completed = purge.observe(&session, jiff::Timestamp::now())?;
    let PurgeCleanup::Observed(completed_cleanup) = purge.outstanding(64)? else {
        bail!("completed cleanup read unsupported");
    };
    ensure!(
        completed_cleanup.complete
            && completed_cleanup.in_progress.is_empty()
            && completed_cleanup.held.count == 0
            && completed_cleanup.failed.count == 0,
        "completed native cleanup remained outstanding"
    );
    // A late duplicate frame reaches native receipt replay after fresh submit
    // has correctly refused the tombstoned observation.
    let mut token = Token::scoped(&["orchestration:operate"])?;
    rpc(
        &token.secret,
        "orchestration.dispatchCommand",
        json!({"type":"thread.delete","commandId":command.as_str(),"threadId":RETENTION_THREAD}),
    )?;
    ensure!(
        purge.observe(&session, jiff::Timestamp::now())? == completed,
        "native duplicate changed deletion attribution"
    );
    let count: i64 = input_database()?.query_row("SELECT count(*) FROM orchestration_command_receipts WHERE command_id=?1 AND command_type='thread.delete'", [command.as_str()], |row| row.get(0))?;
    ensure!(count == 1, "replay created another deletion receipt");
    rpc(
        &token.secret,
        "orchestration.dispatchCommand",
        json!({"type":"thread.delete","commandId":"contract-external-delete","threadId":RETENTION_EXTERNAL}),
    )?;
    token.revoke()?;
    let external = SessionRef::parse(&format!("t3:{RETENTION_EXTERNAL}"))?;
    ensure!(
        purge.observe(&external, jiff::Timestamp::now())? == PurgeObservation::ExternallyAbsent,
        "external deletion was attributed to retention"
    );
    // Native scheduling is asynchronous; the fake's cleanup is synchronous.
    if std::env::var("T3_CONTRACT_STAGE").as_deref() == Ok("real") {
        fs::write(
            checkout
                .parent()
                .context("contract root")?
                .join("purge-timing.json"),
            json!({"in_progress_qualified":false,"in_progress_observed":saw_in_progress,"in_progress_exclusion":"native cleanup can finish before public observation; no provider-free control establishes a minimum interval; TR1 and in_flight_cleanup_wins_over_a_failed_sibling prove classification and backpressure without a timing race"}).to_string(),
        )?;
    }
    Ok(
        json!({"purge_qualified":true,"finished":true,"quiet":true,"pinned":false,"loss_members":loss.members.len(),"changed_native_activity_refused":true,"pinned_loss_set_refused":true,"submitted":true,"native_content_present":true,"live_fork_kept_source":true,"released_source_loss_set":true,"cleanup_completed":true,"same_command_replay":true,"restart_attributed":true,"accepted_resubmission_changed":true,"external_absence":true,"held_cleanup":true,"rejected_replay":rejected_replay,"rejection_exclusion":if rejected_replay { Value::Null } else { json!("native management command refused before recording rejection") },"failed_cleanup_exclusion":"not constructible through management commands; pure classification covers it","receipt_count":count}),
    )
}

/// Authenticated addressed-server identity; local descriptor/CLI versions
/// never supply the qualification identity.
pub fn authenticated_environment() -> Result<Value> {
    let mut token = Token::issue(false)?;
    let config = rpc(&token.secret, "server.getConfig", json!({}))?;
    token.revoke()?;
    Ok(config["environment"].clone())
}

/// Controlled advertised-identity changes on the fake exercise the real
/// admission code. These controls earn no vendor/platform qualification.
pub fn admission_refusals(root: &Path) -> Result<Value> {
    use instrukt_runtime::purge::{PurgeCommandId, PurgeObservation, PurgeOutcome};
    let adapter = T3::default();
    let purge = adapter.purge_capability()?;
    let session = SessionRef::parse(&format!("t3:{RETENTION_THREAD}"))?;
    let PurgeObservation::Observed(baseline) = purge.observe(&session, jiff::Timestamp::now())?
    else {
        return Ok(json!({"qualified":false}));
    };
    let file = root.join("t3-readiness/snapshot.json");
    let bytes = fs::read(&file)?;
    let original: Value = serde_json::from_slice(&bytes)?;
    let checked = (|| -> Result<()> {
        for kind in ["release", "platform", "protocol"] {
            let mut changed = original.clone();
            match kind {
                "release" => changed["environment"]["serverVersion"] = json!("unmatched-release"),
                "platform" => {
                    changed["environment"]["platform"] = json!({"os":"linux","arch":"x64"})
                }
                "protocol" => changed["environment"]["orchestrationProtocolVersion"] = json!(1),
                _ => unreachable!(),
            }
            fs::write(&file, serde_json::to_vec(&changed)?)?;
            let admission = purge.observe(&session, jiff::Timestamp::now())?;
            if let PurgeObservation::Observed(observed) = &admission {
                // A removed admission predicate reaches a real fake-native
                // effect, rather than merely changing a descriptor assertion.
                let effect = purge.submit(
                    observed,
                    &PurgeCommandId::derive(observed)?,
                    jiff::Timestamp::now(),
                )?;
                bail!("unqualified {kind} reached native submission: {effect:?}");
            }
            ensure!(
                matches!(admission, PurgeObservation::Unsupported(_)),
                "unknown {kind} was not refused"
            );
            ensure!(
                adapter.read_state(&session)?.state() != SessionState::Gone,
                "optional {kind} refusal disabled an unrelated live read"
            );
        }
        let mut changed = original.clone();
        changed["environment"]["environmentId"] = json!("changed-addressed-environment");
        fs::write(&file, serde_json::to_vec(&changed)?)?;
        let command = PurgeCommandId::derive(&baseline)?;
        let effect = purge.submit(&baseline, &command, jiff::Timestamp::now())?;
        ensure!(
            effect == PurgeOutcome::Changed,
            "a changed addressed realization reused destructive permission: {effect:?}"
        );
        ensure!(
            input_database()?.query_row(
                "SELECT count(*) FROM orchestration_command_receipts WHERE command_id=?1",
                [command.as_str()],
                |row| row.get::<_, i64>(0)
            )? == 0,
            "changed-realization refusal still issued a native effect"
        );
        Ok(())
    })();
    fs::write(file, bytes)?;
    checked?;
    Ok(
        json!({"qualified":true,"unmatched_release_refused":true,"unexecuted_platform_refused":true,"contradictory_protocol_refused":true,"changed_realization_refused":true,"unrelated_live_read":true}),
    )
}

/// Provider-free launch management: no opening message or provider turn is requested.
pub fn native_launch_contract(root: &Path, project: &str) -> Result<Value> {
    let mut token = Token::issue(true)?;
    let input = json!({"commandId":"contract-keyed-launch","threadId":"contract-keyed-thread","projectId":project,
        "title":"Readable contract title","generateTitle":false,"modelSelection":{"instanceId":"codex","model":"default","options":[{"id":"reasoningEffort","value":"high"}]},
        "runtimeMode":"approval-required","interactionMode":"default","creationSource":"mcp",
        "workspaceStrategy":{"type":"existing_worktree","worktreePath":root.join("project"),"branch":"main"}});
    let first = rpc(&token.secret, "orchestration.launchThread", input.clone())?;
    let second = rpc(&token.secret, "orchestration.launchThread", input)?;
    ensure!(
        first["threadId"] == "contract-keyed-thread" && second["threadId"] == first["threadId"],
        "native fixed-ID launch replay"
    );
    let projection = rpc(
        &token.secret,
        "orchestration.getThreadProjection",
        json!({"threadId":"contract-keyed-thread"}),
    )?;
    let thread = &projection["thread"];
    ensure!(
        thread["runtimeMode"] == "approval-required" && thread["interactionMode"] == "default",
        "native captured mode pair"
    );
    ensure!(
        thread["modelSelection"]["options"] == json!([{"id":"reasoningEffort","value":"high"}]),
        "native launch model-selection options"
    );
    ensure!(
        thread["projectId"] == project
            && thread["worktreePath"] == root.join("project").to_str().unwrap(),
        "native existing-worktree placement"
    );
    ensure!(
        thread["createdBy"] == "user",
        "native WebSocket provenance stamp"
    );
    token.revoke()?;
    Ok(
        json!({"same_thread":true,"modes_retained":true,"options_retained":true,"existing_worktree":true,"native_created_by":"user","opening_provider_turn":"not requested"}),
    )
}

/// The title of the live project the project snapshot lists with id `id`.
fn project_title(id: &str) -> Result<Option<String>> {
    let port = descriptor_port(Path::new(&std::env::var("T3CODE_HOME")?))?;
    let mut token = Token::scoped(&["orchestration:read"])?;
    let client = instrukt_outside::http::build_client(&instrukt_outside::http::ClientConfig {
        follow_redirects: false,
        ..Default::default()
    })?;
    let url = format!("http://127.0.0.1:{port}/api/projects");
    let bearer = format!("Bearer {}", token.secret);
    let body = instrukt_outside::runtime::block_on(async move {
        let resp = client
            .get(&url)
            .header(reqwest::header::AUTHORIZATION, bearer)
            .send()
            .await?;
        resp.error_for_status()?.text().await
    })??;
    let snapshot: Value = serde_json::from_str(&body)?;
    token.revoke()?;
    Ok(snapshot["projects"]
        .as_array()
        .context("project snapshot")?
        .iter()
        .find(|project| project["id"] == id && project["deletedAt"].is_null())
        .and_then(|project| project["title"].as_str().map(str::to_owned)))
}

/// Project registration and resolution: a root without a project is
/// reported, ensured once and then reused, `t3 project add` refuses a root
/// that has one, and a launch for a checkout whose only containing project
/// is rooted at an ancestor registers the checkout and resolves to it. An
/// ensured company home is titled with its repository name; another root
/// keeps the title T3 gives it. `project` is a registered project's root.
pub fn project_boundary(adapter: &T3, root: &Path, project: &Path) -> Result<Value> {
    let added = root.join("added-root");
    fs::create_dir_all(&added)?;
    // Keep one initial check on a one-shot adapter so `instrukt-project-snapshot`
    // issue/revoke stays verified on both real T3 and its fake.
    let before = T3::default().execution_root(&added, ExecutionRootMode::Check)?;
    let ensured = adapter.execution_root(&added, ExecutionRootMode::Ensure)?;
    let company_name = ProjectSlug::parse("contract")?;
    let company = Home::from_env()?.company_dir(&company_name);
    fs::create_dir_all(&company)?;
    let company_project = adapter
        .execution_root(&company, ExecutionRootMode::Ensure)?
        .project_id
        .context("ensured company home project")?;
    let company_title = project_title(&company_project)?;
    ensure!(
        company_title == Some(company_repository(&company_name)?.to_string()),
        "the ensured company home is not titled with its repository name"
    );
    let duplicate = cli(&["project", "add", added.to_str().unwrap()], None);
    let reused = adapter.execution_root(&added, ExecutionRootMode::Ensure)?;
    ensure!(
        ensured.project_id.is_some() && ensured.project_id == reused.project_id,
        "the ensured project is not the one the snapshot lists afterwards"
    );
    let nested = project.join("nested-checkout");
    fs::create_dir_all(&nested)?;
    let request = RuntimeStart {
        place: None,
        launch_modes: None,
        native_launch: Some(NativeLaunch {
            command_id: "contract-ancestor-launch".into(),
            thread_id: "contract-ancestor-thread".into(),
            project_id: String::new(),
            existing_worktree: None,
        }),
        selection: None,
        selection_evidence: None,
        checkout: nested.clone(),
        key: "instrukt:contract:ancestor".into(),
        title: "Ancestor-only contract launch".into(),
        brief: "Never started.".into(),
        worktree: None,
        candidates: None,
    };
    // Mode resolution needs a provider selection the contract does not
    // make; the project is resolved before it, so a refusal after
    // registration still shows where the launch would start.
    let _ = adapter.resolve_launch(&request, None);
    let registered = adapter.execution_root(&nested, ExecutionRootMode::Check)?;
    let ancestor = adapter.execution_root(project, ExecutionRootMode::Check)?;
    Ok(json!({
        "check_before_add": {"present": before.project_id.is_some(), "created": before.created},
        "ensure": {"present": ensured.project_id.is_some(), "created": ensured.created},
        "ensured_title": project_title(ensured.project_id.as_deref().unwrap_or_default())?,
        "company_home_title": company_title,
        "duplicate_add_refused": duplicate.is_err(),
        "ensure_again": {"present": reused.project_id.is_some(), "created": reused.created},
        "ancestor_only_launch_registers_the_checkout": registered.project_id.is_some()
            && registered.project_id != ancestor.project_id,
    }))
}

/// What a thread runs on, as the runtime holds it.
fn held_selection(token: &str, id: &str) -> Result<Value> {
    let projection = rpc(
        token,
        "orchestration.getThreadProjection",
        json!({"threadId": id}),
    )?;
    Ok(projection["thread"]["modelSelection"].clone())
}

/// Provider-free agreement on changing what a live thread runs on: an idle
/// thread takes another provider instance, model and options and keeps its
/// place; a thread with an active run takes a change within its instance and
/// refuses another instance until that run ends. The native names of the
/// refusals are compared as T3 answers them, a repeated command ID included.
pub fn selection_change_contract(adapter: &T3) -> Result<Value> {
    ensure!(
        adapter.supports(Capability::ChangeSelection),
        "T3 adapter must advertise Capability::ChangeSelection"
    );
    let mut read = Token::scoped(&["orchestration:read"])?;
    let mut operate = Token::scoped(&["orchestration:operate"])?;
    let idle = SessionRef::parse(&format!("t3:{WORKTREE_IDLE_THREAD}"))?;
    let active = SessionRef::parse(&format!("t3:{WORKTREE_ACTIVE_THREAD}"))?;
    let missing = SessionRef::parse("t3:contract-missing")?;
    let selection = |instance: &str, kind: &str, model: &str, effort: &str| {
        serde_json::from_value::<AgentSelection>(json!({
            "profile": instance, "kind": kind, "instance": instance,
            "model": model, "effort": effort, "options": {},
        }))
    };
    let codex = selection("codex", "codex", "default", "high")?;
    let claude = selection("claudeAgent", "claude", "claude-sonnet-5-6", "low")?;
    let refusal = |id: &str, command: &str, instance: &str| -> Result<Value> {
        let exit = rpc_exit(
            &operate.secret,
            "orchestration.dispatchCommand",
            json!({"type":"thread.model-selection.set","commandId":command,"threadId":id,
                "modelSelection":{"instanceId":instance,"model":"default"}}),
        )?;
        ensure!(
            exit["_tag"] == "Failure",
            "selection change {command} was not refused"
        );
        Ok(json!({
            "name": exit.pointer("/cause/0/error/cause/name"),
            "detail": exit.pointer("/cause/0/error/detail"),
        }))
    };

    adapter.set_selection(&idle, &codex)?;
    let first = held_selection(&read.secret, WORKTREE_IDLE_THREAD)?;
    adapter.set_selection(&idle, &claude)?;
    let other_instance = held_selection(&read.secret, WORKTREE_IDLE_THREAD)?;

    adapter.set_selection(&active, &codex)?;
    let same_instance_while_active = held_selection(&read.secret, WORKTREE_ACTIVE_THREAD)?;
    ensure!(
        matches!(
            adapter.set_selection(&active, &claude),
            Err(RuntimeError::Failed { .. })
        ),
        "another instance must be refused while a run is active, and stay possible later"
    );
    ensure!(
        held_selection(&read.secret, WORKTREE_ACTIVE_THREAD)? == same_instance_while_active,
        "a refused change must leave the thread on its selection"
    );
    ensure!(
        matches!(
            adapter.set_selection(&missing, &codex),
            Err(RuntimeError::ThreadNotFound { .. })
        ),
        "a change on a missing thread must say the thread is missing"
    );
    let refusals = json!({
        "unknown_instance": refusal(WORKTREE_IDLE_THREAD, "contract-sel-unknown", "nowhere")?,
        "active_run": refusal(WORKTREE_ACTIVE_THREAD, "contract-sel-active", "claudeAgent")?,
        "active_run_repeated": refusal(WORKTREE_ACTIVE_THREAD, "contract-sel-active", "claudeAgent")?,
        "missing_thread": refusal("contract-missing", "contract-sel-missing", "claudeAgent")?,
    });
    read.revoke()?;
    operate.revoke()?;
    Ok(json!({
        "idle_first": first,
        "idle_other_instance": other_instance,
        "active_same_instance": same_instance_while_active,
        "refusals": refusals,
    }))
}

/// A subscription to T3's thread changes after `after`: every item sent until
/// `last` holds for one.
fn thread_changes(
    token: &str,
    after: u64,
    begin: &dyn Fn(&Value) -> Result<()>,
    last: &dyn Fn(&Value) -> bool,
) -> Result<Vec<Value>> {
    let mut socket = connect(token)?;
    let send = |socket: &mut tungstenite::WebSocket<TcpStream>, frame: Value| {
        socket.send(Message::Text(frame.to_string().into()))
    };
    send(
        &mut socket,
        json!({"_tag":"Request","id":"contract","tag":"orchestration.subscribeShell","headers":[],
            "payload":{"afterSequence":after,"httpSnapshotFallback":true,"requestCompletionMarker":true}}),
    )?;
    let deadline = Instant::now() + BOUND;
    let mut items = Vec::new();
    while Instant::now() < deadline {
        let Message::Text(text) = socket.read()? else {
            continue;
        };
        let frame: Value = serde_json::from_str(&text)?;
        for frame in frame.as_array().cloned().unwrap_or_else(|| vec![frame]) {
            match frame["_tag"].as_str() {
                Some("Ping") => send(&mut socket, json!({"_tag":"Pong"}))?,
                Some("Pong") => {}
                Some("Chunk") => {
                    send(&mut socket, json!({"_tag":"Ack","requestId":"contract"}))?;
                    for item in frame["values"].as_array().context("stream values")? {
                        items.push(item.clone());
                        if last(item) {
                            return Ok(items);
                        }
                        begin(item)?;
                    }
                }
                _ => bail!("the thread change stream ended"),
            }
        }
    }
    bail!("the thread change stream did not send what was expected: {items:?}")
}

/// Provider-free agreement on how a run that ended on its quota is noticed and
/// continued: the stream opens after the newest event without the threads there
/// are and sends a thread's change once, and a run the thread did not execute is not
/// continued.
pub fn exhausted_run_contract(adapter: &T3) -> Result<Value> {
    ensure!(
        adapter.supports(Capability::ContinueRun),
        "T3 adapter must advertise Capability::ContinueRun"
    );
    let mut read = Token::scoped(&["orchestration:read"])?;
    let mut operate = Token::scoped(&["orchestration:operate"])?;
    let idle = SessionRef::parse(&format!("t3:{WORKTREE_IDLE_THREAD}"))?;
    let selection = |model: &str| {
        serde_json::from_value::<AgentSelection>(json!({
            "profile": "codex", "kind": "codex", "instance": "codex",
            "model": model, "effort": "high", "options": {},
        }))
    };
    let kind = |item: &Value, name: &str| item["kind"] == name;
    let changed =
        |item: &Value| kind(item, "thread.updated") && item["thread"]["id"] == WORKTREE_IDLE_THREAD;

    let family = rpc(
        &read.secret,
        "orchestration.getThreadFamily",
        json!({"threadId": "contract-missing"}),
    )?;
    let head = family["snapshotSequence"]
        .as_u64()
        .context("a missing thread's family names the newest event")?;
    let next = selection("default")?;
    let first = thread_changes(
        &read.secret,
        head,
        &|item| {
            if kind(item, "synchronized") {
                adapter.set_selection(&idle, &next)?;
            }
            Ok(())
        },
        &changed,
    )?;
    let change = first.last().context("the thread's change")?;
    let sequence = change["sequence"].as_u64().context("its sequence")?;
    let again = thread_changes(&read.secret, sequence, &|_| Ok(()), &|item| {
        kind(item, "synchronized")
    })?;

    // The adapter's own watch opens the same stream and ends when stopped.
    let mut watch = adapter.capacity_watch().context("the adapter's watch")?;
    let stop = watch.stopper();
    let mut watching = Vec::new();
    watch.watch(&Home::from_env()?, &mut |report| {
        if let CapacityReport::Watching { gap } = report {
            watching.push(gap);
            stop();
        }
    })?;

    let held = held_selection(&read.secret, WORKTREE_IDLE_THREAD)?;
    ensure!(
        adapter
            .continue_run(&idle, "run:contract-never", &selection("gpt-6.1-sol")?)
            .is_err(),
        "a run the thread did not execute must not be continued"
    );
    ensure!(
        held_selection(&read.secret, WORKTREE_IDLE_THREAD)? == held,
        "a refused continuation must leave the thread on its selection"
    );
    let refused = rpc_exit(
        &operate.secret,
        "orchestration.dispatchCommand",
        json!({"type":"message.dispatch","commandId":"contract-continue","threadId":WORKTREE_IDLE_THREAD,
            "messageId":"contract-continue","text":"","attachments":[],"createdBy":"agent",
            "creationSource":"mcp","modelSelection":{"instanceId":"codex","model":"default"},
            "manualContinuationOfRunId":"run:contract-never","dispatchMode":{"type":"start_immediately"}}),
    )?;
    read.revoke()?;
    operate.revoke()?;
    Ok(json!({
        "missing_family_threads": family["threads"],
        "threads_sent_first": first.iter().any(|item| {
            kind(item, "snapshot-required")
                || (kind(item, "snapshot") && item["snapshot"]["threads"] != json!([]))
        }),
        "caught_up_before_change": first.iter().any(|item| kind(item, "synchronized")),
        "change_after_head": sequence > head,
        "null_failure_class": change["thread"].get("lastErrorClass") == Some(&Value::Null),
        "change_sent_again": again.iter().any(|item| changed(item)
            && item["sequence"].as_u64().is_some_and(|sent| sent <= sequence)),
        "watch_reports_gap": watching,
        "continuation_refused": {
            "tag": refused["_tag"],
            "name": refused.pointer("/cause/0/error/cause/name"),
            "detail": refused.pointer("/cause/0/error/detail"),
        },
    }))
}

/// Provider-free `worktree_activity` agreement across real T3 and its fake:
/// unregistered checkout -> Idle, idle/other/missing-hint/deleted -> Idle,
/// active (deferred start -> preparing) -> Active with or without hint_session.
pub fn worktree_activity_contract(adapter: &T3, root: &Path, project: &Path) -> Result<Value> {
    ensure!(
        adapter.supports(Capability::WorktreeActivity),
        "T3 adapter must advertise Capability::WorktreeActivity"
    );
    let idle_wt = root.join("wt-idle");
    let active_wt = root.join("wt-active");
    let other_wt = root.join("wt-other");
    let unregistered = root.join("wt-unregistered");
    for dir in [&idle_wt, &active_wt, &other_wt, &unregistered] {
        fs::create_dir_all(dir)?;
    }

    let idle_session = SessionRef::parse(&format!("t3:{WORKTREE_IDLE_THREAD}"))?;
    let active_session = SessionRef::parse(&format!("t3:{WORKTREE_ACTIVE_THREAD}"))?;
    let missing_session = SessionRef::parse("t3:contract-missing")?;

    let expected_active = format!("active:{WORKTREE_ACTIVE_THREAD}");
    let unregistered_idle =
        adapter.worktree_activity(&unregistered, &unregistered, None)? == WorktreeActivity::Idle;
    ensure!(
        unregistered_idle,
        "unregistered checkout must report WorktreeActivity::Idle"
    );
    let idle_with_hint = adapter.worktree_activity(project, &idle_wt, Some(&idle_session))?
        == WorktreeActivity::Idle;
    ensure!(
        idle_with_hint,
        "idle thread with hint must report WorktreeActivity::Idle"
    );
    let idle_without_hint =
        adapter.worktree_activity(project, &idle_wt, None)? == WorktreeActivity::Idle;
    ensure!(
        idle_without_hint,
        "idle thread without hint must report WorktreeActivity::Idle"
    );
    let active_with_hint =
        match adapter.worktree_activity(project, &active_wt, Some(&active_session))? {
            WorktreeActivity::Active { session, .. } => format!("active:{}", session.id),
            WorktreeActivity::Idle => "idle".into(),
        };
    ensure!(
        active_with_hint == expected_active,
        "deferred-start preparing thread with hint must report {expected_active}, got {active_with_hint}"
    );
    let active_without_hint = match adapter.worktree_activity(project, &active_wt, None)? {
        WorktreeActivity::Active { session, .. } => format!("active:{}", session.id),
        WorktreeActivity::Idle => "idle".into(),
    };
    ensure!(
        active_without_hint == expected_active,
        "deferred-start preparing thread without hint must report {expected_active}, got {active_without_hint}"
    );
    let other_worktree_idle =
        adapter.worktree_activity(project, &other_wt, Some(&active_session))?
            == WorktreeActivity::Idle
            && adapter.worktree_activity(project, &other_wt, None)? == WorktreeActivity::Idle;
    ensure!(
        other_worktree_idle,
        "other worktree must report WorktreeActivity::Idle"
    );
    let missing_hint_idle =
        adapter.worktree_activity(project, &other_wt, Some(&missing_session))?
            == WorktreeActivity::Idle;
    ensure!(
        missing_hint_idle,
        "missing hint session must report WorktreeActivity::Idle"
    );

    let mut token = Token::scoped(&["orchestration:operate"])?;
    rpc(
        &token.secret,
        "orchestration.dispatchCommand",
        json!({
            "type": "thread.delete",
            "commandId": "contract-wt-active-delete",
            "threadId": WORKTREE_ACTIVE_THREAD,
        }),
    )?;
    token.revoke()?;

    let deleted_idle = adapter.worktree_activity(project, &active_wt, Some(&active_session))?
        == WorktreeActivity::Idle
        && adapter.worktree_activity(project, &active_wt, None)? == WorktreeActivity::Idle;
    ensure!(
        deleted_idle,
        "deleted thread must report WorktreeActivity::Idle"
    );

    Ok(json!({
        "supports": true,
        "unregistered_idle": unregistered_idle,
        "idle_with_hint": idle_with_hint,
        "idle_without_hint": idle_without_hint,
        "active_with_hint": active_with_hint,
        "active_without_hint": active_without_hint,
        "other_worktree_idle": other_worktree_idle,
        "missing_hint_idle": missing_hint_idle,
        "deleted_idle": deleted_idle,
    }))
}

/// Fake-only controls for provider-dependent live shell states and fault modes.
pub fn fake_worktree_activity_controls(adapter: &T3, root: &Path, project: &Path) -> Result<Value> {
    let state = root.join("t3-state");
    let wt_ctrl = root.join("wt-control");
    let wt_sub = root.join("wt-subagent");
    fs::create_dir_all(&wt_ctrl)?;
    fs::create_dir_all(&wt_sub)?;

    let seed = |id: &str, mut value: Value| -> Result<()> {
        let project_id = serde_json::from_slice::<Value>(&fs::read(
            state.join("contract-thread.json"),
        )?)?["projectId"]
            .clone();
        value["threadId"] = json!(id);
        value["projectId"] = project_id;
        value["checkout"] = json!(project.to_string_lossy());
        value["title"] = json!(id);
        value["messages"] = json!([]);
        fs::write(state.join(format!("{id}.json")), value.to_string())?;
        Ok(())
    };

    // Pending runtime request on an idle-status shell -> Active
    seed(
        "ctrl-req",
        json!({"status":"idle","pendingRequestCount":1,"archived":false,"worktreePath":wt_ctrl}),
    )?;
    ensure!(
        matches!(
            adapter.worktree_activity(project, &wt_ctrl, None)?,
            WorktreeActivity::Active { ref session, .. } if session.id.as_str() == "ctrl-req"
        ),
        "pendingRuntimeRequest must report Active"
    );

    // Archived thread with running status -> Idle
    seed(
        "ctrl-req",
        json!({"status":"running","pendingRequestCount":0,"archived":true,"archivedAt":"2026-11-10T00:00:00Z","worktreePath":wt_ctrl}),
    )?;
    ensure!(
        adapter.worktree_activity(project, &wt_ctrl, Some(&SessionRef::parse("t3:ctrl-req")?))?
            == WorktreeActivity::Idle,
        "archived thread must report Idle"
    );

    // activityRunStatus on idle shell -> Active
    seed(
        "ctrl-req",
        json!({"status":"idle","pendingRequestCount":0,"archived":false,"activityRunStatus":"running","worktreePath":wt_ctrl}),
    )?;
    ensure!(
        matches!(
            adapter.worktree_activity(
                project,
                &wt_ctrl,
                Some(&SessionRef::parse("t3:ctrl-req")?)
            )?,
            WorktreeActivity::Active { .. }
        ),
        "non-null activityRunStatus must report Active"
    );

    // pendingBackgroundTasks & blockedOnThreadWait -> Active and read_state Waiting
    seed(
        "ctrl-req",
        json!({"status":"idle","pendingRequestCount":0,"archived":false,"pendingBackgroundTasks":[{"taskId":"bg-1"}],"worktreePath":wt_ctrl}),
    )?;
    ensure!(
        matches!(
            adapter.worktree_activity(project, &wt_ctrl, None)?,
            WorktreeActivity::Active { .. }
        ),
        "pendingBackgroundTasks must report Active"
    );
    ensure!(
        adapter
            .read_state(&SessionRef::parse("t3:ctrl-req")?)?
            .state()
            == SessionState::Waiting,
        "read_state must observe pendingBackgroundTasks as Waiting"
    );

    seed(
        "ctrl-req",
        json!({"status":"idle","pendingRequestCount":0,"archived":false,"blockedOnThreadWait":true,"worktreePath":wt_ctrl}),
    )?;
    ensure!(
        matches!(
            adapter.worktree_activity(project, &wt_ctrl, None)?,
            WorktreeActivity::Active { .. }
        ),
        "blockedOnThreadWait must report Active"
    );
    ensure!(
        adapter
            .read_state(&SessionRef::parse("t3:ctrl-req")?)?
            .state()
            == SessionState::Waiting,
        "read_state must observe blockedOnThreadWait as Waiting"
    );

    // Passive waiting (e.g. PR watch without pendingBackgroundTasks or blockedOnThreadWait) ->
    // read_state Waiting and worktree_activity Idle
    seed(
        "ctrl-req",
        json!({"status":"waiting","pendingRequestCount":0,"archived":false,"pendingBackgroundTasks":[],"blockedOnThreadWait":false,"worktreePath":wt_ctrl}),
    )?;
    ensure!(
        adapter
            .read_state(&SessionRef::parse("t3:ctrl-req")?)?
            .state()
            == SessionState::Waiting,
        "read_state must observe passive waiting as Waiting"
    );
    ensure!(
        adapter.worktree_activity(project, &wt_ctrl, None)? == WorktreeActivity::Idle,
        "passive waiting without background tasks or blocked wait must report Idle"
    );
    fs::remove_file(state.join("ctrl-req.json"))?;

    // Delegated subagent in wt_sub whose parent sits in project root (parent parked in waiting;
    // subagent omitted from `t3 thread list` and discovered via `getThreadFamily`).
    seed(
        "ctrl-parent",
        json!({"status":"waiting","pendingRequestCount":0,"archived":false,"worktreePath":null,"pendingBackgroundTasks":[{"taskId":"bg-sub","childThreadId":"ctrl-child"}]}),
    )?;
    seed(
        "ctrl-child",
        json!({"status":"running","pendingRequestCount":0,"archived":false,"worktreePath":wt_sub,"lineage":{"parentThreadId":"ctrl-parent","rootThreadId":"ctrl-parent","relationshipToParent":"subagent"}}),
    )?;
    ensure!(
        adapter
            .read_state(&SessionRef::parse("t3:ctrl-parent")?)?
            .state()
            == SessionState::Waiting,
        "read_state must observe parent parked on live delegate as Waiting"
    );
    ensure!(
        matches!(
            adapter.worktree_activity(project, &wt_sub, None)?,
            WorktreeActivity::Active { ref session, .. } if session.id.as_str() == "ctrl-child"
        ),
        "delegated subagent running in target worktree must report Active"
    );

    // Malformed family response -> Err(RuntimeError)
    fs::write(
        state.join("family-malformed"),
        json!({"_tag":"Success","value":{"threads":"not-an-array"}}).to_string(),
    )?;
    ensure!(
        adapter
            .worktree_activity(
                project,
                &wt_sub,
                Some(&SessionRef::parse("t3:ctrl-parent")?)
            )
            .is_err(),
        "malformed getThreadFamily envelope must fail closed"
    );
    ensure!(
        adapter
            .read_state(&SessionRef::parse("t3:ctrl-parent")?)
            .is_err(),
        "read_state must fail closed on malformed getThreadFamily envelope"
    );
    fs::remove_file(state.join("family-malformed"))?;

    // Unreachable family RPC -> Err(RuntimeError)
    fs::write(state.join("family-failure"), "")?;
    ensure!(
        adapter
            .worktree_activity(
                project,
                &wt_sub,
                Some(&SessionRef::parse("t3:ctrl-parent")?)
            )
            .is_err(),
        "unreachable getThreadFamily must fail closed"
    );
    ensure!(
        adapter
            .read_state(&SessionRef::parse("t3:ctrl-parent")?)
            .is_err(),
        "read_state must fail closed on unreachable getThreadFamily"
    );
    fs::remove_file(state.join("family-failure"))?;
    fs::remove_file(state.join("ctrl-child.json"))?;
    fs::remove_file(state.join("ctrl-parent.json"))?;

    Ok(json!({
        "pending_request_active": true,
        "archived_idle": true,
        "activity_run_status_active": true,
        "pending_background_tasks_active": true,
        "blocked_on_thread_wait_active": true,
        "delegated_subagent_active": true,
        "malformed_fails_closed": true,
        "unreachable_fails_closed": true,
    }))
}

pub fn real(root: &Path) -> Result<()> {
    grammar()?;
    let _server = Server::start(root)?;
    let home = Home::from_env()?;
    let env = instrukt_core::config::Env::from_process();
    // Declared after `_server` so `ReadTokenLease::drop` revokes the leased
    // session before the server stops even on early return or panic.
    let adapter = T3::long_lived(env.clone());
    let advertised = authenticated_environment()?;
    fs::write(
        root.join("authenticated-environment.json"),
        serde_json::to_vec_pretty(&advertised)?,
    )?;
    let release_file = root.join("release.json");
    let mut selected: Value = serde_json::from_slice(&fs::read(&release_file)?)?;
    selected["authenticated_environment"] = advertised.clone();
    fs::write(&release_file, serde_json::to_vec_pretty(&selected)?)?;
    let readiness = readiness()?;
    let configured = configured_homes(root)?;
    let mut token = Token::issue(true)?;
    let db = instrukt_core::state_db::rusqlite::Connection::open_with_flags(
        Path::new(&std::env::var("T3CODE_HOME")?).join("userdata/statev2.sqlite"),
        instrukt_core::state_db::rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    use instrukt_core::state_db::rusqlite::OptionalExtension as _;
    let find_project = || -> Result<Option<String>> {
        Ok(db
            .query_row(
                "SELECT project_id FROM projection_projects WHERE workspace_root=?1",
                [root.join("project").to_str().unwrap()],
                |row| row.get(0),
            )
            .optional()?)
    };
    if find_project()?.is_none() {
        cli(
            &[
                "project",
                "add",
                root.join("project").to_str().unwrap(),
                "--title",
                "Contract",
            ],
            None,
        )?;
    }
    let project = find_project()?.context("registered temporary project")?;
    let native_launch = native_launch_contract(root, &project)?;
    let projects = project_boundary(&adapter, root, &root.join("project"))?;
    let project_clone = project_clone_contract(&adapter, root, &root.join("project"))?;
    let id = "contract-thread";
    rpc(
        &token.secret,
        "orchestration.dispatchCommand",
        json!({"type":"thread.create","commandId":"contract-create","threadId":id,"projectId":project,"title":"contract · instrukt:contract","modelSelection":{"instanceId":"codex","model":"default"},"runtimeMode":"approval-required","interactionMode":"default","createdBy":"user","creationSource":"web","branch":null,"worktreePath":null}),
    )?;
    rpc(
        &token.secret,
        "orchestration.dispatchCommand",
        json!({"type":"message.dispatch","commandId":"contract-defer","threadId":id,"messageId":"contract-input","text":"contract deferred input","attachments":[],"createdBy":"user","creationSource":"web","dispatchMode":{"type":"defer_start"}}),
    )?;
    let shown: Value = serde_json::from_str(&cli(
        &["thread", "show", "--json", "--messages", "100", id],
        None,
    )?)?;
    let source = adapter.cold_text_source(&home, &env)?;
    let _only = [SessionId::parse(id)?];
    let mut position = None;
    let mut conversations = Vec::new();
    loop {
        let changes = source.text_since(position.as_ref())?;
        position = Some(changes.position);
        conversations.extend(changes.conversations);
        if !changes.has_more {
            break;
        }
    }
    ensure!(
        conversations
            .iter()
            .any(|c| c.conversation().as_str() == id),
        "real cold text projection payloads absent"
    );
    let mut unchanged = source.text_since(position.as_ref())?;
    ensure!(
        unchanged.conversations.is_empty() && !unchanged.has_more,
        "unchanged cold text source duplicated records"
    );
    adapter.send(
        &SessionRef::parse(&format!("t3:{id}"))?,
        "contract queued input",
    )?;
    let mut changed = false;
    loop {
        let changes = source.text_since(Some(&unchanged.position))?;
        changed |= !changes.conversations.is_empty();
        unchanged = changes;
        if !unchanged.has_more {
            break;
        }
    }
    ensure!(changed, "durable input change was not observed");
    // Verify live orchestration.getThreadProjection returns runs[], messages[], and runtimeRequests[]
    // and exposes the typed missing-thread cause through its native Defect chain.
    let live_projection = rpc(
        &token.secret,
        "orchestration.getThreadProjection",
        json!({"threadId": id}),
    )?;
    ensure!(
        live_projection["runs"].is_array()
            && live_projection["messages"].is_array()
            && live_projection["runtimeRequests"].is_array(),
        "orchestration.getThreadProjection must expose runs[], messages[], and runtimeRequests[]"
    );
    let missing_exit = rpc_exit(
        &token.secret,
        "orchestration.getThreadProjection",
        json!({"threadId": "contract-missing"}),
    )?;
    ensure!(
        missing_exit
            .pointer("/cause/0/error/cause/cause/name")
            .and_then(Value::as_str)
            == Some("ProjectionStoreThreadNotFoundError"),
        "missing thread must retain its typed ProjectionStoreThreadNotFoundError cause: {missing_exit}"
    );
    verify_projection_and_family_wire_parity(&token.secret, id)?;
    let result = observe(&adapter, id)?;
    let websocket = websocket_dispatch(&adapter, id)?;
    let turn_files = turn_files_contract(&adapter, root, &project, id)?;
    let idle_wt = root.join("wt-idle");
    let active_wt = root.join("wt-active");
    fs::create_dir_all(&idle_wt)?;
    fs::create_dir_all(&active_wt)?;
    rpc(
        &token.secret,
        "orchestration.dispatchCommand",
        json!({"type":"thread.create","commandId":"contract-wt-idle-create","threadId":WORKTREE_IDLE_THREAD,"projectId":project,"title":"contract wt idle","modelSelection":{"instanceId":"codex","model":"default"},"runtimeMode":"approval-required","interactionMode":"default","createdBy":"user","creationSource":"web","branch":"contract/wt-idle","worktreePath":idle_wt}),
    )?;
    rpc(
        &token.secret,
        "orchestration.dispatchCommand",
        json!({"type":"thread.create","commandId":"contract-wt-active-create","threadId":WORKTREE_ACTIVE_THREAD,"projectId":project,"title":"contract wt active","modelSelection":{"instanceId":"codex","model":"default"},"runtimeMode":"approval-required","interactionMode":"default","createdBy":"user","creationSource":"web","branch":"contract/wt-active","worktreePath":active_wt}),
    )?;
    rpc(
        &token.secret,
        "orchestration.dispatchCommand",
        json!({"type":"message.dispatch","commandId":"contract-wt-active-defer","threadId":WORKTREE_ACTIVE_THREAD,"messageId":"contract-wt-active-input","text":"contract wt active input","attachments":[],"createdBy":"user","creationSource":"web","dispatchMode":{"type":"defer_start"}}),
    )?;
    let selection_change = selection_change_contract(&adapter)?;
    let exhausted_run = exhausted_run_contract(&adapter)?;
    let worktree_activity = worktree_activity_contract(&adapter, root, &root.join("project"))?;
    retention_fixture(&token.secret, &project, root)?;
    let retention = retention(&root.join("project"))?;
    let behavioral_activity = behavioral_activity(&adapter, &root.join("project"), id)?;
    // Keep one missing-thread projection on a one-shot adapter so
    // `instrukt-thread-read` issue/revoke remains verified against real T3.
    ensure!(
        T3::default()
            .read_state(&SessionRef::parse("t3:contract-missing")?)?
            .state()
            == SessionState::Gone,
        "unknown thread meaning"
    );
    token.revoke()?;
    // Revoke the shared read lease explicitly before stopping the disposable server.
    adapter.shutdown();
    // History reads T3's database at rest: the text read retains the
    // fixture thread with every human UI message T3 persisted of it, each with
    // its role and text as T3 holds them, and nothing else T3 wrote of it;
    // an unchanged second extraction loads nothing.
    drop(_server);
    let history = |args: &[&str]| -> Result<Value> {
        let mut command = Command::new(env!("CARGO_BIN_EXE_instrukt"));
        command.current_dir(root.join("project")).args(args);
        let output = process::output(&mut command, None, BOUND)?;
        ensure!(
            output.status.success(),
            "real instrukt history boundary failed"
        );
        Ok(serde_json::from_slice(&output.stdout)?)
    };
    let extracted = history(&["history", "extract", "--json"])?;
    ensure!(
        extracted["loaded"]
            .as_u64()
            .is_some_and(|loaded| loaded > 0),
        "history extraction loaded nothing"
    );
    let retained = history(&["history", "show", source.identity(), id])?;
    ensure!(
        retained["thread"]["id"] == id,
        "history retained another thread"
    );
    let users = |messages: Vec<Value>, native: bool| -> Result<Vec<(String, String)>> {
        let mut users = Vec::new();
        for message in messages {
            if serde_json::from_value::<Role>(message["role"].clone())? == Role::User
                && (!native
                    || (message["createdBy"] == "user"
                        && matches!(message["creationSource"].as_str(), Some("web" | "mobile"))))
            {
                let id = message["id"].as_str().context("message id")?.to_owned();
                let text = message["text"].as_str().context("message text")?.to_owned();
                users.push((id, text));
            }
        }
        users.sort();
        Ok(users)
    };
    let persisted = {
        let db = input_database()?;
        let mut statement = db.prepare(
            "SELECT payload_json FROM orchestration_v2_projection_messages WHERE thread_id=?1",
        )?;
        let payloads = statement
            .query_map([id], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        users(
            payloads
                .iter()
                .map(|payload| serde_json::from_str(payload))
                .collect::<Result<_, _>>()?,
            true,
        )?
    };
    ensure!(
        persisted
            .iter()
            .any(|(message, _)| message == "contract-input"),
        "T3 persisted no fixture user message"
    );
    ensure!(
        users(
            retained["messages"]
                .as_array()
                .context("retained messages")?
                .clone(),
            false
        )? == persisted,
        "history retained other user messages than T3 persisted"
    );
    ensure!(
        ["runs", "subagents", "turnItems"]
            .iter()
            .all(|kind| retained.get(kind).is_none()),
        "history retained records beside messages"
    );
    let again = history(&["history", "extract", "--json"])?;
    ensure!(
        again["loaded"] == 0,
        "unchanged history extraction loaded again"
    );
    fs::write(
        root.join("real.json"),
        json!({"authenticated_environment":advertised,"adapter":result,"fixture":shown,"readiness":readiness,"configured":configured,"websocket_dispatch":websocket,"turn_files":turn_files,"native_launch":native_launch,"retention":retention,"projects":projects,"project_clone":project_clone,"worktree_activity":worktree_activity,"selection_change":selection_change,"exhausted_run":exhausted_run,"behavioral_activity":behavioral_activity})
            .to_string(),
    )?;
    Ok(())
}

pub fn project_clone_contract(adapter: &T3, root: &Path, project: &Path) -> Result<Value> {
    use std::io::Write as _;

    ensure!(
        adapter.supports(Capability::ProjectClone),
        "T3 adapter must advertise ProjectClone"
    );
    let home = Home::from_env()?;
    let t3_projects = Path::new(&std::env::var("T3CODE_HOME")?).join("projects");
    let remotes = root.join("clone-remotes");
    fs::create_dir_all(remotes.join("contract"))?;
    let mut gitconfig = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(std::env::var("GIT_CONFIG_GLOBAL")?)?;
    writeln!(
        gitconfig,
        "\n[url \"{}/\"]\n\tinsteadOf = git@github.com:\n\tinsteadOf = https://github.com/",
        remotes.display()
    )?;
    drop(gitconfig);

    let source = remotes.join("contract/clone-source.git");
    instrukt_core::git::run(
        project,
        ["clone", "--quiet", "--bare", ".", source.to_str().unwrap()],
    )?;
    let now = jiff::Timestamp::now();
    let started = adapter.ensure_project(&home, "contract/clone-source", now)?;
    let started_id = match started {
        ProjectFetch::Fetching { project_id } => project_id,
        other => bail!("expected Fetching when starting clone, got {other:?}"),
    };
    let mut ready_pair = None;
    common::wait_until("project clone completes", BOUND, || {
        match adapter.ensure_project(&home, "contract/clone-source", jiff::Timestamp::now()) {
            Ok(ProjectFetch::Ready { project_id, root }) => {
                ready_pair = Some((project_id, root));
                true
            }
            Ok(ProjectFetch::Fetching { .. }) => false,
            other => panic!("unexpected clone poll result: {other:?}"),
        }
    });
    let (ready_id, cloned_root) = ready_pair.context("completed clone")?;
    let repeated =
        adapter.ensure_project(&home, "contract/clone-source", jiff::Timestamp::now())?;
    let repeated_same = matches!(
        repeated,
        ProjectFetch::Ready { ref project_id, ref root }
            if project_id == &ready_id && root == &cloned_root
    );

    // Pre-existing empty project at the destination: T3 reuses its projectId.
    let reused_source = remotes.join("contract/clone-reused.git");
    instrukt_core::git::run(
        project,
        [
            "clone",
            "--quiet",
            "--bare",
            ".",
            reused_source.to_str().unwrap(),
        ],
    )?;
    let reused_dest = t3_projects.join("clone-reused");
    fs::create_dir_all(&reused_dest)?;
    let existing_id = adapter
        .execution_root(&reused_dest, ExecutionRootMode::Ensure)?
        .project_id
        .context("pre-registered empty project id")?;
    let reused_started = adapter.ensure_project(&home, "contract/clone-reused", now)?;
    let reused_id_matches = matches!(
        reused_started,
        ProjectFetch::Fetching { ref project_id } if project_id == &existing_id
    );
    let mut reused_ready_id = None;
    common::wait_until("reused project clone completes", BOUND, || {
        match adapter.ensure_project(&home, "contract/clone-reused", jiff::Timestamp::now()) {
            Ok(ProjectFetch::Ready { project_id, .. }) => {
                reused_ready_id = Some(project_id);
                true
            }
            Ok(ProjectFetch::Fetching { .. }) => false,
            other => panic!("unexpected reused clone poll result: {other:?}"),
        }
    });

    // Failing clone: stays Failed within cooldown, retries after cooldown.
    let bad_started = adapter.ensure_project(&home, "contract/missing", now)?;
    ensure!(
        matches!(bad_started, ProjectFetch::Fetching { .. }),
        "expected Fetching for missing source, got {bad_started:?}"
    );
    let mut has_reason = false;
    common::wait_until("missing clone fails", BOUND, || {
        match adapter.ensure_project(&home, "contract/missing", jiff::Timestamp::now()) {
            Ok(ProjectFetch::Failed { reason }) => {
                has_reason = !reason.trim().is_empty();
                true
            }
            Ok(ProjectFetch::Fetching { .. }) => false,
            other => panic!("unexpected failing clone poll result: {other:?}"),
        }
    });
    let ended = jiff::Timestamp::now();
    let within_cooldown = adapter.ensure_project(
        &home,
        "contract/missing",
        ended + jiff::SignedDuration::from_mins(5),
    )?;
    let stayed_failed = matches!(within_cooldown, ProjectFetch::Failed { .. });
    let after_cooldown = adapter.ensure_project(
        &home,
        "contract/missing",
        ended + jiff::SignedDuration::from_mins(20),
    )?;
    let retried_after_cooldown = matches!(after_cooldown, ProjectFetch::Fetching { .. });
    // Wait for the retried failure to settle before teardown.
    common::wait_until("retried missing clone settles", BOUND, || {
        matches!(
            adapter.ensure_project(&home, "contract/missing", jiff::Timestamp::now()),
            Ok(ProjectFetch::Failed { .. })
        )
    });

    Ok(json!({
        "supports": true,
        "id_matches_start": ready_id == started_id,
        "under_new_projects_root": cloned_root.starts_with(&t3_projects),
        "repeated_same": repeated_same,
        "reused_existing_project_id": reused_id_matches && reused_ready_id.as_deref() == Some(existing_id.as_str()),
        "failed_has_reason": has_reason,
        "stayed_failed_within_cooldown": stayed_failed,
        "retried_after_cooldown": retried_after_cooldown,
    }))
}

pub fn behavioral_activity(adapter: &T3, project: &Path, expected_thread: &str) -> Result<Value> {
    use instrukt_runtime::purge::{ExecutionRevision, PurgeObservation};

    let home = Home::from_env()?;
    let env = instrukt_core::config::Env::from_process();
    ensure!(
        adapter.supports(Capability::BehavioralActivity),
        "T3 adapter must advertise BehavioralActivity"
    );
    let source = adapter.behavioral_activity_source(&home, &env)?;
    ensure!(
        !source.source_identity().is_empty(),
        "behavioral activity source identity must be non-empty"
    );
    let checkouts = [project.to_path_buf()];
    let mut position = None;
    let mut sessions = Vec::new();
    let incarnation = loop {
        let batch = source.read_changes(&checkouts, position.as_ref(), 100)?;
        position = Some(batch.next_position);
        sessions.extend(batch.sessions);
        if !batch.more {
            break batch.incarnation;
        }
    };
    ensure!(
        !incarnation.as_str().is_empty(),
        "behavioral activity batch omitted incarnation"
    );

    let expected = SessionRef::parse(&format!("t3:{expected_thread}"))?;
    let found = sessions
        .iter()
        .find(|session| session.session == expected)
        .context("behavioral activity read omitted the contract thread")?;
    ensure!(
        !found.execution_revision.as_str().is_empty(),
        "behavioral activity session omitted execution_revision"
    );

    let idle_ref = SessionRef::parse(&format!("t3:{WORKTREE_IDLE_THREAD}"))?;
    let idle_found = sessions
        .iter()
        .find(|session| session.session == idle_ref)
        .context("behavioral activity read omitted WORKTREE_IDLE_THREAD")?;
    ensure!(
        idle_found.settled && idle_found.acts.is_empty(),
        "idle worktree thread must be settled with no provider acts"
    );

    let active_ref = SessionRef::parse(&format!("t3:{WORKTREE_ACTIVE_THREAD}"))?;
    let active_found = sessions
        .iter()
        .find(|session| session.session == active_ref)
        .context("behavioral activity read omitted WORKTREE_ACTIVE_THREAD")?;

    // Verify exact `execution_revision` parity against the live purge
    // observation surface (`ThreadPurge::observe`) on the same T3 adapter.
    let purge = adapter.purge_capability()?;
    let check_purge_revision = |target: &SessionRef,
                                behavioral_rev: &ExecutionRevision|
     -> Result<bool> {
        match purge.observe(target, jiff::Timestamp::now())? {
            PurgeObservation::Observed(loss) => {
                let member = loss
                    .members
                    .iter()
                    .find(|m| m.session == *target)
                    .context("purge observation omitted observed thread")?;
                ensure!(
                    member.execution == *behavioral_rev,
                    "behavioral activity execution_revision ({}) differs from purge observation ({})",
                    behavioral_rev.as_str(),
                    member.execution.as_str()
                );
                Ok(true)
            }
            PurgeObservation::Unsupported(_) => Ok(false),
            other => bail!("unexpected purge observation for {target}: {other:?}"),
        }
    };
    let purge_revision_matches = check_purge_revision(&expected, &found.execution_revision)?;
    let idle_purge_revision_matches =
        check_purge_revision(&idle_ref, &idle_found.execution_revision)?;

    for act in &found.acts {
        ensure!(
            !act.native_item_id.is_empty(),
            "behavioral act omitted native_item_id"
        );
    }

    let unchanged = source.read_changes(&checkouts, position.as_ref(), 100)?;
    ensure!(
        unchanged.sessions.is_empty() && !unchanged.more,
        "unchanged behavioral activity read duplicated sessions"
    );
    Ok(json!({
        "supports": true,
        "observed_thread": true,
        "observed_idle_thread": true,
        "observed_active_thread": true,
        "idle_settled": idle_found.settled,
        "active_settled": active_found.settled,
        "execution_revision_matches_purge": purge_revision_matches,
        "idle_execution_revision_matches_purge": idle_purge_revision_matches,
        "provider_free_acts_count": found.acts.len(),
        "unchanged_empty": true,
        "provider_only_exclusions": [
            "command_execution",
            "file_change",
            "file_search",
            "web_search",
            "mcp_tool_call"
        ]
    }))
}

pub fn overlay(root: &Path) -> Result<()> {
    let links = overlay_links(root)?;
    fs::write(root.join("overlay.json"), links.to_string())?;
    Ok(())
}

fn grammar() -> Result<()> {
    let commands: [(&str, &[&str], &[&str]); 5] = [
        ("server", &["--help"], &["--base-dir", "--no-browser"]),
        ("project add", &["project", "add", "--help"], &["--title"]),
        (
            "start",
            &["thread", "start", "--help"],
            &["--title", "--provider", "--model", "--worktree", "--branch"],
        ),
        (
            "list",
            &["thread", "list", "--help"],
            &["--project", "--json"],
        ),
        (
            "show",
            &["thread", "show", "--help"],
            &["--messages", "--json"],
        ),
    ];
    let mut grammar = std::collections::BTreeMap::new();
    for (command, args, consumed) in commands {
        let help = cli(args, None)?;
        let declarations: Vec<_> = help
            .lines()
            .filter_map(|line| {
                let declaration = line.trim().split_once("  ")?.0;
                consumed
                    .contains(&declaration.split_whitespace().next()?)
                    .then(|| declaration.to_owned())
            })
            .collect();
        grammar.insert(command, declarations);
    }
    insta::assert_json_snapshot!(grammar, @r###"
    {
      "list": [
        "--project string",
        "--json"
      ],
      "project add": [
        "--title string"
      ],
      "server": [
        "--base-dir string",
        "--no-browser"
      ],
      "show": [
        "--messages integer",
        "--json"
      ],
      "start": [
        "--title string",
        "--provider string",
        "--model string",
        "--worktree string",
        "--branch string"
      ]
    }
    "###);
    Ok(())
}
