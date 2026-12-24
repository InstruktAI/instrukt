//! Real-binary CLI integration scenarios for
//! `project/instrukt/spec/feature/runner/outbound-tunnel-ingress`.

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use anyhow::{Context as _, Result};
use instrukt_core::config::GLOBAL_SCHEMA_VERSION;
use sha2::{Digest as _, Sha256};

use crate::common::{TestEnv, stderr, stdout, wait_until};

#[derive(Default)]
struct MockCloudflareState {
    requests: Vec<(String, String)>,
    tunnels: HashMap<String, (String, String, serde_json::Value, bool)>,
    dns: HashMap<String, (String, String, String, bool)>,
    next_id: u64,
}

struct MockCloudflare {
    url: String,
    state: Arc<Mutex<MockCloudflareState>>,
    stop: Arc<AtomicBool>,
}

impl MockCloudflare {
    fn start() -> Result<Self> {
        let server = tiny_http::Server::http("127.0.0.1:0")
            .map_err(|e| anyhow::anyhow!("failed to start mock Cloudflare server: {e}"))?;
        let addr = server
            .server_addr()
            .to_ip()
            .context("mock Cloudflare server address is not IP")?;
        let state = Arc::new(Mutex::new(MockCloudflareState::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let st_clone = state.clone();
        let stop_clone = stop.clone();

        thread::spawn(move || {
            while !stop_clone.load(Ordering::Relaxed) {
                let Ok(Some(mut req)) = server.recv_timeout(Duration::from_millis(20)) else {
                    continue;
                };
                let method = req.method().as_str().to_owned();
                let url = req.url().to_owned();
                let mut body = String::new();
                let _ = req.as_reader().read_to_string(&mut body);
                let json: serde_json::Value =
                    serde_json::from_str(&body).unwrap_or(serde_json::Value::Null);

                let (status, resp) = {
                    let mut st = st_clone
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    st.requests.push((method.clone(), url.clone()));
                    if method == "GET" && url.starts_with("/zones?") {
                        (
                            200,
                            serde_json::json!({
                                "success": true,
                                "result": [{"id": "zone-1", "name": "example.com"}],
                                "errors": []
                            }),
                        )
                    } else if method == "GET" && url.starts_with("/accounts/acct-test/cfd_tunnel?")
                    {
                        let name = url
                            .split("name=")
                            .nth(1)
                            .and_then(|s| s.split('&').next())
                            .unwrap_or("");
                        let matched: Vec<serde_json::Value> = st
                            .tunnels
                            .iter()
                            .filter(|(_, (n, _, _, _))| n == name)
                            .map(|(id, (n, _, _, _))| {
                                serde_json::json!({
                                    "id": id,
                                    "name": n,
                                    "remote_config": true,
                                    "config_src": "cloudflare"
                                })
                            })
                            .collect();
                        (
                            200,
                            serde_json::json!({"success": true, "result": matched, "errors": []}),
                        )
                    } else if method == "POST" && url == "/accounts/acct-test/cfd_tunnel" {
                        st.next_id += 1;
                        let id = format!("tun-{}", st.next_id);
                        let name = json["name"].as_str().unwrap_or_default().to_owned();
                        let token = format!("SECRET-TUNNEL-TOKEN-{name}");
                        st.tunnels.insert(
                            id.clone(),
                            (name.clone(), token, serde_json::json!([]), false),
                        );
                        (
                            200,
                            serde_json::json!({
                                "success": true,
                                "result": {
                                    "id": id,
                                    "name": name,
                                    "remote_config": true,
                                    "config_src": "cloudflare"
                                },
                                "errors": []
                            }),
                        )
                    } else if method == "GET" && url.ends_with("/configurations") {
                        let tid = url.split('/').nth(4).unwrap_or_default();
                        let rules = st
                            .tunnels
                            .get(tid)
                            .map(|(_, _, r, _)| r.clone())
                            .unwrap_or_else(|| serde_json::json!([]));
                        (
                            200,
                            serde_json::json!({
                                "success": true,
                                "result": {"config": {"ingress": rules}},
                                "errors": []
                            }),
                        )
                    } else if method == "PUT" && url.ends_with("/configurations") {
                        let tid = url.split('/').nth(4).unwrap_or_default().to_owned();
                        let rules = json["config"]["ingress"].clone();
                        if let Some(entry) = st.tunnels.get_mut(&tid) {
                            entry.2 = rules;
                        }
                        (
                            200,
                            serde_json::json!({"success": true, "result": {}, "errors": []}),
                        )
                    } else if method == "GET" && url.ends_with("/token") {
                        let tid = url.split('/').nth(4).unwrap_or_default();
                        let tok = st
                            .tunnels
                            .get(tid)
                            .map(|(_, t, _, _)| t.clone())
                            .unwrap_or_default();
                        (
                            200,
                            serde_json::json!({"success": true, "result": tok, "errors": []}),
                        )
                    } else if method == "DELETE" && url.ends_with("/connections") {
                        let tid = url.split('/').nth(4).unwrap_or_default().to_owned();
                        if let Some(entry) = st.tunnels.get_mut(&tid) {
                            entry.3 = true;
                        }
                        (
                            200,
                            serde_json::json!({"success": true, "result": null, "errors": []}),
                        )
                    } else if method == "DELETE"
                        && url.starts_with("/accounts/acct-test/cfd_tunnel/")
                    {
                        let tid = url.split('/').nth(4).unwrap_or_default().to_owned();
                        st.tunnels.remove(&tid);
                        (
                            200,
                            serde_json::json!({"success": true, "result": null, "errors": []}),
                        )
                    } else if method == "GET" && url.starts_with("/zones/zone-1/dns_records?") {
                        let name = url
                            .split("name=")
                            .nth(1)
                            .and_then(|s| s.split('&').next())
                            .unwrap_or("");
                        let matched: Vec<serde_json::Value> = st
                            .dns
                            .iter()
                            .filter(|(_, (_, n, _, _))| n == name)
                            .map(|(id, (t, n, c, p))| {
                                serde_json::json!({
                                    "id": id, "type": t, "name": n, "content": c, "proxied": p
                                })
                            })
                            .collect();
                        (
                            200,
                            serde_json::json!({"success": true, "result": matched, "errors": []}),
                        )
                    } else if method == "POST" && url == "/zones/zone-1/dns_records" {
                        st.next_id += 1;
                        let id = format!("dns-{}", st.next_id);
                        st.dns.insert(
                            id.clone(),
                            (
                                json["type"].as_str().unwrap_or_default().to_owned(),
                                json["name"].as_str().unwrap_or_default().to_owned(),
                                json["content"].as_str().unwrap_or_default().to_owned(),
                                json["proxied"].as_bool().unwrap_or(false),
                            ),
                        );
                        (
                            200,
                            serde_json::json!({"success": true, "result": {"id": id}, "errors": []}),
                        )
                    } else if method == "DELETE" && url.starts_with("/zones/zone-1/dns_records/") {
                        let did = url.split('/').nth(4).unwrap_or_default().to_owned();
                        st.dns.remove(&did);
                        (
                            200,
                            serde_json::json!({"success": true, "result": {"id": did}, "errors": []}),
                        )
                    } else {
                        (
                            404,
                            serde_json::json!({"success": false, "result": null, "errors": [{"code": 404}]}),
                        )
                    }
                };
                let mut response =
                    tiny_http::Response::from_string(resp.to_string()).with_status_code(status);
                if let Ok(header) =
                    tiny_http::Header::from_bytes("Content-Type", "application/json")
                {
                    response = response.with_header(header);
                }
                if let Ok(header) =
                    tiny_http::Header::from_bytes("Ratelimit-Policy", "\"default\";q=1200;w=300")
                {
                    response = response.with_header(header);
                }
                if let Ok(header) =
                    tiny_http::Header::from_bytes("Ratelimit", "\"default\";r=100;t=300")
                {
                    response = response.with_header(header);
                }
                let _ = req.respond(response);
            }
        });

        Ok(Self {
            url: format!("http://{addr}"),
            state,
            stop,
        })
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, MockCloudflareState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl Drop for MockCloudflare {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

struct TunnelServiceManager {
    child: std::process::Child,
    socket: std::path::PathBuf,
    _dir: tempfile::TempDir,
    unit: String,
    unit_file: std::path::PathBuf,
    scheduler_name: &'static str,
}

impl TunnelServiceManager {
    fn new(env: &mut TestEnv) -> Result<Self> {
        let python = env
            .command(std::path::Path::new("/usr/bin/which"), env.home())
            .arg("python3")
            .output()
            .context("locating python3")?;
        let python = String::from_utf8(python.stdout)?.trim().to_owned();
        let (script, unit_base, commands, scheduler_name): (&str, &str, &[&str], &str) =
            if cfg!(target_os = "macos") {
                (
                    "launchd.py",
                    "ai.instrukt.tunnel.plist",
                    &["launchctl"],
                    "launchd",
                )
            } else {
                (
                    "systemd.py",
                    "instrukt-tunnel.service",
                    &["systemctl", "loginctl"],
                    "systemd",
                )
            };
        let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/support")
            .join(script);
        let dir = tempfile::Builder::new()
            .prefix("instrukt-tunnel-mgr-")
            .tempdir_in("/tmp")?;
        let socket = dir.path().join("control");
        let units = std::path::PathBuf::from(
            env.injected("SYSTEMD_UNIT_PATH")
                .context("missing SYSTEMD_UNIT_PATH")?,
        );
        let mut command = env.command(std::path::Path::new(&python), env.home());
        command
            .arg(&script)
            .arg("serve")
            .arg(&socket)
            .arg(&units)
            .stdout(std::process::Stdio::null());
        let child = command
            .spawn()
            .context("spawning stand-in service manager")?;
        wait_until(
            "the tunnel service manager's socket",
            Duration::from_secs(5),
            || socket.exists(),
        );
        for cmd in commands {
            let wrapper = env.path("runtime-bin").join(cmd);
            std::fs::write(
                &wrapper,
                format!(
                    "#!/bin/sh\nexec '{python}' '{}' call '{}' \"$@\"\n",
                    script.display(),
                    socket.display()
                ),
            )?;
            std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755))?;
        }
        let unit_file_name = env.service_name(unit_base);
        let (unit, unit_file) = if cfg!(target_os = "macos") {
            let agents = std::path::PathBuf::from(
                env.injected("INSTRUKT_LAUNCH_AGENTS_DIR")
                    .context("missing INSTRUKT_LAUNCH_AGENTS_DIR")?,
            );
            (
                unit_file_name.trim_end_matches(".plist").to_owned(),
                agents.join(&unit_file_name),
            )
        } else {
            (unit_file_name.clone(), units.join(&unit_file_name))
        };
        let mgr = Self {
            child,
            socket,
            _dir: dir,
            unit,
            unit_file,
            scheduler_name,
        };
        if !cfg!(target_os = "macos") {
            mgr.request(&["linger", "yes"])?;
        }
        Ok(mgr)
    }

    fn request(&self, args: &[&str]) -> Result<serde_json::Value> {
        use std::io::{BufRead as _, Write as _};
        let mut socket = std::os::unix::net::UnixStream::connect(&self.socket)?;
        serde_json::to_writer(&mut socket, args)?;
        socket.write_all(b"\n")?;
        let mut line = String::new();
        std::io::BufReader::new(socket).read_line(&mut line)?;
        Ok(serde_json::from_str(&line)?)
    }

    fn launches(&self) -> Result<usize> {
        let reply = self.request(&["inspect", &self.unit])?;
        Ok(reply["launches"].as_array().map_or(0, Vec::len))
    }

    fn stop_unit(&self) -> Result<()> {
        if cfg!(target_os = "macos") {
            self.request(&["hold", &self.unit])?;
        } else {
            self.request(&["disable", "--now", &self.unit])?;
        }
        Ok(())
    }
}

impl Drop for TunnelServiceManager {
    fn drop(&mut self) {
        use std::io::Write as _;
        if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(&self.socket) {
            let _ = stream.write_all(b"[\"shutdown\"]\n");
        } else {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

fn install_synthetic_cloudflared(
    env: &TestEnv,
    log_path: &std::path::Path,
    ready_file: &std::path::Path,
) -> Result<std::path::PathBuf> {
    let python = env
        .command(std::path::Path::new("/usr/bin/which"), env.home())
        .arg("python3")
        .output()
        .context("locating python3")?;
    let python = String::from_utf8(python.stdout)?.trim().to_owned();
    let script = env.path("synthetic-cloudflared.py");
    std::fs::write(
        &script,
        format!(
            r#"import hashlib, http.server, json, os, signal, socketserver, sys

LOG = {log:?}
READY_FILE = {ready:?}

argv = sys.argv[1:]
metrics = None
token_file = None
for i, arg in enumerate(argv):
    if arg == "--metrics" and i + 1 < len(argv):
        metrics = argv[i + 1]
    elif arg == "--token-file" and i + 1 < len(argv):
        token_file = argv[i + 1]

token_sha256 = None
if token_file and os.path.isfile(token_file):
    with open(token_file, "rb") as f:
        token_sha256 = hashlib.sha256(f.read().strip()).hexdigest()

entry = {{
    "argv": argv,
    "token_sha256": token_sha256,
    "has_tunnel_token_env": "TUNNEL_TOKEN" in os.environ,
    "has_tunnel_token_file_env": "TUNNEL_TOKEN_FILE" in os.environ,
}}
with open(LOG, "a") as f:
    f.write(json.dumps(entry) + "\n")

host, port_s = metrics.rsplit(":", 1)
port = int(port_s)

# Use ThreadingTCPServer rather than http.server.HTTPServer to avoid
# HTTPServer.server_bind's socket.getfqdn reverse lookup on loopback, which
# holds the port bound but not listening for 35 s on hosted macOS runners.
class ReusableServer(socketserver.ThreadingTCPServer):
    allow_reuse_address = True
    daemon_threads = True

class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        code = 200
        try:
            with open(READY_FILE) as f:
                code = int(f.read().strip())
        except Exception:
            code = 503
        body = b'{{"status":200,"readyConnections":4}}\n' if code == 200 else b'{{"status":503,"readyConnections":0}}\n'
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    def log_message(self, format, *args):
        pass

server = ReusableServer((host, port), Handler)
def handle_term(signum, frame):
    os._exit(0)
signal.signal(signal.SIGTERM, handle_term)
signal.signal(signal.SIGINT, handle_term)
server.serve_forever()
"#,
            log = log_path.display().to_string(),
            ready = ready_file.display().to_string(),
        ),
    )?;
    let bin = env.path("runtime-bin/cloudflared");
    std::fs::write(
        &bin,
        format!("#!/bin/sh\nexec '{python}' '{}' \"$@\"\n", script.display()),
    )?;
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755))?;
    Ok(bin)
}

fn free_loopback_port() -> Result<u16> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    Ok(listener.local_addr()?.port())
}

fn token_sha256(token: &str) -> String {
    hex::encode(Sha256::digest(token.trim().as_bytes()))
}

fn configure_cf_env(env: &mut TestEnv, cf: &MockCloudflare) {
    env.set_env("INSTRUKT_CLOUDFLARE_API_URL", &cf.url);
    env.set_env("CLOUDFLARE_API_TOKEN", "CF-OPERATOR-MASTER-TOKEN");
    env.set_env("CLOUDFLARE_ACCOUNT_ID", "acct-test");
}

// spec: project/instrukt/spec/feature/runner/outbound-tunnel-ingress UC-OTI1
#[test]
fn provision_establishes_tunnel_fail_closed_routes_proxied_dns_and_never_prints_token() -> Result<()>
{
    let cf = MockCloudflare::start()?;
    let mut env = TestEnv::new();
    configure_cf_env(&mut env, &cf);
    // Freeze clock deterministically and initialize `state/instrukt.db` (then
    // immediately release its writer lock) so `record_handover` writes
    // Cloudflare call counts and per-window allowance marks.
    env.set_env("INSTRUKT_NOW", "2026-12-20T14:00:00Z");
    drop(instrukt_core::state_db::StateDb::open(
        &instrukt_core::home::Home::at_user_home(env.home().to_path_buf()),
    )?);
    let token_out = env.path("acme-tunnel.token");
    let token_out_str = token_out.to_str().context("non-utf8 token_out path")?;

    let assert = env
        .run(
            env.home(),
            [
                "ingress",
                "provision",
                "--company",
                "acme",
                "--zone",
                "example.com",
                "--receiver-port",
                "8787",
                "--token-out",
                token_out_str,
                "--json",
            ],
        )
        .success();

    let out = stdout(&assert);
    let err = stderr(&assert);
    assert!(
        !out.contains("SECRET-TUNNEL-TOKEN") && !err.contains("SECRET-TUNNEL-TOKEN"),
        "tunnel token leaked in CLI output"
    );
    assert!(
        !out.contains("CF-OPERATOR-MASTER-TOKEN") && !err.contains("CF-OPERATOR-MASTER-TOKEN"),
        "Cloudflare API token leaked in CLI output"
    );

    let summary: serde_json::Value = serde_json::from_str(&out)?;
    assert_eq!(summary["hostname"], "in-acme.example.com");
    assert_eq!(summary["tunnel_name"], "instrukt-company-acme");
    assert_eq!(summary["tunnel_created"], true);
    assert_eq!(summary["config_updated"], true);
    assert_eq!(summary["dns_action"], "created");

    assert_eq!(
        std::fs::read_to_string(&token_out)?,
        "SECRET-TUNNEL-TOKEN-instrukt-company-acme"
    );
    let mode = std::fs::metadata(&token_out)?.permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    let st = cf.lock_state();
    assert_eq!(st.tunnels.len(), 1);
    let (tid, (_, _, rules, _)) = st.tunnels.iter().next().context("missing tunnel")?;
    assert_eq!(
        rules,
        &serde_json::json!([
            {
                "hostname": "in-acme.example.com",
                "path": "^/hooks/inbound/",
                "service": "http://127.0.0.1:8787"
            },
            {
                "service": "http_status:404"
            }
        ])
    );
    assert_eq!(st.dns.len(), 1);
    let (_, (dtype, dname, dcontent, proxied)) = st.dns.iter().next().context("missing dns")?;
    assert_eq!(dtype, "CNAME");
    assert_eq!(dname, "in-acme.example.com");
    assert_eq!(dcontent, &format!("{tid}.cfargotunnel.com"));
    assert!(*proxied);

    // Verify `ingress.provision` is recorded in `state/activity.db` with a
    // pointer-only subject and zero token material.
    let activity_conn = instrukt_core::state_db::rusqlite::Connection::open(
        env.instrukt_home().join("state/activity.db"),
    )?;
    let (action, subject, outcome): (String, Option<String>, String) = activity_conn.query_row(
        "SELECT action, subject, outcome FROM governed_actions WHERE action = 'ingress.provision' ORDER BY id DESC LIMIT 1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    assert_eq!(action, "ingress.provision");
    assert_eq!(subject.as_deref(), Some("acme@example.com"));
    assert_eq!(outcome, "completed");

    // Verify multi-request Cloudflare allowance headers collapse into one
    // per-window row in `state/instrukt.db` (no sub-second reset_at duplicates).
    let state_conn = instrukt_core::state_db::rusqlite::Connection::open(
        env.instrukt_home().join("state/instrukt.db"),
    )?;
    let (allowance_rows, reset_at): (i64, String) = state_conn.query_row(
        "SELECT count(*), min(reset_at) FROM outside_allowance_marks WHERE service = 'cloudflare'",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    assert_eq!(allowance_rows, 1);
    assert_eq!(reset_at, "2026-12-20T14:05:00Z");
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/outbound-tunnel-ingress UC-OTI2
#[test]
fn route_updates_reuse_tunnel_idempotently_and_refuse_invalid_targets_before_calling_api()
-> Result<()> {
    let cf = MockCloudflare::start()?;
    let mut env = TestEnv::new();
    configure_cf_env(&mut env, &cf);

    // Initial provision.
    env.run(
        env.home(),
        [
            "ingress",
            "provision",
            "--company",
            "acme",
            "--zone",
            "example.com",
            "--receiver-port",
            "8787",
        ],
    )
    .success();

    // Add a public connector route `/chat=8790`.
    let add = env
        .run(
            env.home(),
            [
                "ingress",
                "provision",
                "--company",
                "acme",
                "--zone",
                "example.com",
                "--receiver-port",
                "8787",
                "--route",
                "/chat=8790",
                "--json",
            ],
        )
        .success();
    let summary: serde_json::Value = serde_json::from_str(&stdout(&add))?;
    assert_eq!(summary["tunnel_created"], false);
    assert_eq!(summary["config_updated"], true);
    assert_eq!(summary["dns_action"], "unchanged");

    {
        let st = cf.lock_state();
        assert_eq!(st.tunnels.len(), 1);
        assert_eq!(st.dns.len(), 1);
        let (_, (_, _, rules, _)) = st.tunnels.iter().next().context("missing tunnel")?;
        assert_eq!(
            rules,
            &serde_json::json!([
                {
                    "hostname": "in-acme.example.com",
                    "path": "^/hooks/inbound/",
                    "service": "http://127.0.0.1:8787"
                },
                {
                    "hostname": "in-acme.example.com",
                    "path": "^/chat(/|$)",
                    "service": "http://127.0.0.1:8790"
                },
                {
                    "service": "http_status:404"
                }
            ])
        );
    }

    // Invalid paths and targets fail BEFORE any API call hits Cloudflare.
    let before_invalid = cf.lock_state().requests.len();
    for bad in [
        "/=8790",
        "/hooks/inbound=9000",
        "/_instrukt/receiver=9000",
        "/chat.*=8790",
        "/chat=0",
        "/chat=http://10.0.0.5:8790",
    ] {
        env.run(
            env.home(),
            [
                "ingress",
                "provision",
                "--company",
                "acme",
                "--zone",
                "example.com",
                "--route",
                bad,
            ],
        )
        .failure();
    }
    assert_eq!(
        cf.lock_state().requests.len(),
        before_invalid,
        "invalid routes must fail before calling Cloudflare API"
    );
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/outbound-tunnel-ingress UC-OTI3
#[test]
fn revoking_one_company_removes_its_dns_and_tunnel_without_touching_siblings() -> Result<()> {
    let cf = MockCloudflare::start()?;
    let mut env = TestEnv::new();
    configure_cf_env(&mut env, &cf);

    for company in ["acme", "beta"] {
        env.run(
            env.home(),
            [
                "ingress",
                "provision",
                "--company",
                company,
                "--zone",
                "example.com",
            ],
        )
        .success();
    }
    assert_eq!(cf.lock_state().tunnels.len(), 2);
    assert_eq!(cf.lock_state().dns.len(), 2);

    let rev = env
        .run(
            env.home(),
            [
                "ingress",
                "revoke",
                "--company",
                "acme",
                "--zone",
                "example.com",
                "--json",
            ],
        )
        .success();
    let summary: serde_json::Value = serde_json::from_str(&stdout(&rev))?;
    assert_eq!(summary["hostname"], "in-acme.example.com");
    assert_eq!(summary["dns_deleted"], true);
    assert_eq!(summary["connections_cleared"], true);
    assert_eq!(summary["tunnel_deleted"], true);

    let st = cf.lock_state();
    assert_eq!(st.tunnels.len(), 1);
    assert!(
        st.tunnels
            .values()
            .any(|(name, _, _, _)| name == "instrukt-company-beta")
    );
    assert_eq!(st.dns.len(), 1);
    assert!(
        st.dns
            .values()
            .any(|(_, name, _, _)| name == "in-beta.example.com")
    );

    // Verify `ingress.revoke` is recorded in `state/activity.db`.
    let activity_conn = instrukt_core::state_db::rusqlite::Connection::open(
        env.instrukt_home().join("state/activity.db"),
    )?;
    let (action, subject, outcome): (String, Option<String>, String) = activity_conn.query_row(
        "SELECT action, subject, outcome FROM governed_actions WHERE action = 'ingress.revoke' ORDER BY id DESC LIMIT 1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    assert_eq!(action, "ingress.revoke");
    assert_eq!(subject.as_deref(), Some("acme@example.com"));
    assert_eq!(outcome, "completed");
    Ok(())
}

// spec: project/instrukt/spec/feature/runner/outbound-tunnel-ingress UC-OTI4
#[test]
fn guest_tunnel_install_check_and_status_report_health_without_disclosing_token() -> Result<()> {
    let mut env = TestEnv::new();
    let manager = TunnelServiceManager::new(&mut env)?;
    let metrics_port = free_loopback_port()?;
    let log_path = env.path("cloudflared.log");
    let ready_file = env.path("ready-status.txt");
    std::fs::write(&ready_file, "200\n")?;

    let home_dir = env.instrukt_home();
    std::fs::create_dir_all(home_dir.join("state"))?;
    let machine_id = "0123456789abcdef0123456789abcdef";
    std::fs::write(home_dir.join("state/machine-id"), format!("{machine_id}\n"))?;
    let token_v1 = "TUNNEL-SECRET-VALUE-V1";
    let staged_token = env.path("staged-tunnel.token");
    // Include a trailing newline to prove `secrets set --from-file` + `install`
    // converges cleanly without token-hash drift.
    std::fs::write(&staged_token, format!("{token_v1}\n"))?;
    std::fs::set_permissions(&staged_token, std::fs::Permissions::from_mode(0o600))?;
    env.run(
        env.home(),
        [
            "secrets",
            "set",
            "CLOUDFLARE_TUNNEL_TOKEN",
            "--from-file",
            staged_token
                .to_str()
                .context("non-utf8 staged token path")?,
        ],
    )
    .success();

    let global_yaml = format!(
        "schema_version: {GLOBAL_SCHEMA_VERSION}\ningress:\n  computer: {machine_id}\n  port: 8787\n  url: https://in-acme.example.com\n  tunnel:\n    token: ${{CLOUDFLARE_TUNNEL_TOKEN}}\n    metrics_port: {metrics_port}\n"
    );
    std::fs::write(home_dir.join("instrukt.yaml"), &global_yaml)?;

    // 0. Missing `cloudflared` on PATH fails closed with an actionable diagnostic and leaks no token.
    let missing_out = env
        .run(env.home(), ["install", "--module", "events", "--json"])
        .failure();
    let missing_stdout = stdout(&missing_out);
    let missing_stderr = stderr(&missing_out);
    assert!(!missing_stdout.contains(token_v1));
    assert!(!missing_stderr.contains(token_v1));
    let missing_report: serde_json::Value = serde_json::from_str(&missing_stdout)?;
    insta::assert_json_snapshot!(missing_report["findings"], @r#"
    [
      "outbound tunnel: `cloudflared` binary not found on PATH; install `cloudflared` (2025.4.0 or later for `--token-file` support) onto PATH and rerun `instrukt install`"
    ]
    "#);
    assert!(
        !home_dir.join("state/tunnel.token").exists(),
        "token file must not be written before cloudflared is present"
    );

    // Install synthetic `cloudflared` on PATH.
    let _cloudflared_bin = install_synthetic_cloudflared(&env, &log_path, &ready_file)?;

    // 1. Converge native tunnel service with `instrukt install --module events`.
    let install_out = env
        .run(env.home(), ["install", "--module", "events"])
        .success();
    assert!(!stdout(&install_out).contains(token_v1));
    assert!(!stderr(&install_out).contains(token_v1));

    // Verify native unit file exists and never discloses the token.
    let unit_text = std::fs::read_to_string(&manager.unit_file)?;
    assert!(!unit_text.contains(token_v1), "token leaked into unit file");

    // Verify 0600 single-token file exists inside state/.
    let token_file = home_dir.join("state/tunnel.token");
    assert_eq!(std::fs::read_to_string(&token_file)?.trim(), token_v1);
    assert_eq!(
        std::fs::metadata(&token_file)?.permissions().mode() & 0o777,
        0o600
    );

    // Wait for the managed synthetic `cloudflared` process to log launch and bind `/ready`.
    wait_until(
        "managed cloudflared process ready",
        Duration::from_secs(5),
        || {
            std::fs::read_to_string(&log_path)
                .ok()
                .is_some_and(|s| !s.trim().is_empty())
                && std::net::TcpStream::connect(("127.0.0.1", metrics_port)).is_ok()
        },
    );
    let first_log = std::fs::read_to_string(&log_path)?;
    assert!(!first_log.contains(token_v1), "token leaked into args/log");
    let first_entry: serde_json::Value =
        serde_json::from_str(first_log.lines().next().context("missing launch log")?)?;
    assert_eq!(
        first_entry["argv"],
        serde_json::json!([
            "tunnel",
            "--no-autoupdate",
            "--metrics",
            format!("127.0.0.1:{metrics_port}"),
            "run",
            "--token-file",
            token_file.display().to_string(),
        ])
    );
    assert_eq!(first_entry["token_sha256"], token_sha256(token_v1));
    assert_eq!(first_entry["has_tunnel_token_env"], false);
    assert_eq!(first_entry["has_tunnel_token_file_env"], false);
    assert_eq!(manager.launches()?, 1);

    // 2. Check healthy status, idempotent repeat `install` (no restart), and `install --check`.
    env.run(env.home(), ["install", "--module", "events", "--check"])
        .success();
    env.run(env.home(), ["install", "--module", "events"])
        .success();
    assert_eq!(
        manager.launches()?,
        1,
        "repeat install must reuse healthy native tunnel service without restarting"
    );
    let status_ok = env
        .run(env.home(), ["events", "status", "--json"])
        .success();
    let status_text = stdout(&status_ok);
    assert!(!status_text.contains(token_v1));
    let status_json: serde_json::Value = serde_json::from_str(&status_text)?;
    assert_eq!(status_json["ingress"]["tunnel"]["state"], "ready");
    assert_eq!(status_json["ingress"]["tunnel"]["ready"], true);
    assert_eq!(status_json["ingress"]["tunnel"]["service_running"], true);
    assert_eq!(status_json["ingress"]["tunnel"]["service"], manager.unit);
    assert_eq!(
        status_json["ingress"]["tunnel"]["scheduler"],
        manager.scheduler_name
    );
    assert_eq!(
        status_json["ingress"]["tunnel"]["url"],
        "https://in-acme.example.com"
    );
    let tunnel_resource = status_json["infrastructure"]["resources"]
        .as_array()
        .and_then(|arr| arr.iter().find(|r| r["name"] == "outbound tunnel"))
        .context("missing outbound tunnel infrastructure resource")?;
    assert_eq!(tunnel_resource["disposition"], "reused");

    // 3. Simulate edge disconnect (`/ready` returns 503): check fails and status reports unhealthy.
    std::fs::write(&ready_file, "503\n")?;
    let unhealthy_check = env
        .run(env.home(), ["install", "--module", "events", "--check"])
        .failure();
    assert!(!stdout(&unhealthy_check).contains(token_v1));
    assert!(!stderr(&unhealthy_check).contains(token_v1));

    let status_bad = env
        .run(env.home(), ["events", "status", "--json"])
        .success();
    let bad_text = stdout(&status_bad);
    assert!(!bad_text.contains(token_v1));
    let bad_json: serde_json::Value = serde_json::from_str(&bad_text)?;
    assert_eq!(bad_json["ingress"]["tunnel"]["state"], "unhealthy");
    assert_eq!(bad_json["ingress"]["tunnel"]["service_running"], true);
    assert_eq!(bad_json["ingress"]["tunnel"]["ready"], false);

    // 4. Simulate stopped service (e.g. quiesced migration): check fails, status reports stopped,
    //    and `install` restarts it cleanly.
    manager.stop_unit()?;
    let stopped_check = env
        .run(env.home(), ["install", "--module", "events", "--check"])
        .failure();
    assert!(!stdout(&stopped_check).contains(token_v1));
    let status_stopped = env
        .run(env.home(), ["events", "status", "--json"])
        .success();
    let stopped_json_val: serde_json::Value = serde_json::from_str(&stdout(&status_stopped))?;
    assert_eq!(stopped_json_val["ingress"]["tunnel"]["state"], "stopped");
    assert_eq!(
        stopped_json_val["ingress"]["tunnel"]["service_running"],
        false
    );

    // Recover the stopped service before rotating while running.
    std::fs::write(&ready_file, "200\n")?;
    env.run(env.home(), ["install", "--module", "events"])
        .success();
    wait_until(
        "restarted cloudflared ready",
        Duration::from_secs(5),
        || {
            manager.launches().unwrap_or(0) >= 2
                && std::net::TcpStream::connect(("127.0.0.1", metrics_port)).is_ok()
        },
    );
    let launches_before_rotate = manager.launches()?;

    // 4b. Rotate token WHILE RUNNING (simulating graduation or key rotation):
    //     `install` stops owned service, updates 0600 token file, and starts a new process.
    let token_v2 = "TUNNEL-SECRET-VALUE-V2-GRADUATED";
    std::fs::write(
        home_dir.join("secrets.env"),
        format!("CLOUDFLARE_TUNNEL_TOKEN={token_v2}\n"),
    )?;
    std::fs::set_permissions(
        home_dir.join("secrets.env"),
        std::fs::Permissions::from_mode(0o600),
    )?;
    let rotated = env
        .run(env.home(), ["install", "--module", "events"])
        .success();
    assert!(!stdout(&rotated).contains(token_v2));
    assert!(!stderr(&rotated).contains(token_v2));
    assert_eq!(std::fs::read_to_string(&token_file)?.trim(), token_v2);
    wait_until(
        "rotated cloudflared process launched with v2 token",
        Duration::from_secs(5),
        || {
            manager.launches().unwrap_or(0) > launches_before_rotate
                && std::fs::read_to_string(&log_path)
                    .ok()
                    .and_then(|s| s.lines().last().map(str::to_owned))
                    .and_then(|line| serde_json::from_str::<serde_json::Value>(&line).ok())
                    .is_some_and(|v| v["token_sha256"] == token_sha256(token_v2))
                && std::net::TcpStream::connect(("127.0.0.1", metrics_port)).is_ok()
        },
    );
    let log_after_rotate = std::fs::read_to_string(&log_path)?;
    assert!(!log_after_rotate.contains(token_v2));
    env.run(env.home(), ["install", "--module", "events", "--check"])
        .success();

    // Verify `config validate --global` and `config get --global` stay clean and secret-free.
    env.run(env.home(), ["config", "validate", "--global"])
        .success();
    let shown = env.run(env.home(), ["config", "get", "--global"]).success();
    assert!(!stdout(&shown).contains(token_v2));
    assert!(stdout(&shown).contains("${CLOUDFLARE_TUNNEL_TOKEN}"));

    // 5. Removing `ingress.tunnel` withdraws native unit and token file cleanly.
    std::fs::write(
        home_dir.join("instrukt.yaml"),
        format!("schema_version: {GLOBAL_SCHEMA_VERSION}\ningress:\n  computer: {machine_id}\n"),
    )?;
    env.run(env.home(), ["install", "--module", "events"])
        .success();
    assert!(!manager.unit_file.exists(), "unit file should be withdrawn");
    assert!(!token_file.exists(), "tunnel.token should be withdrawn");
    let status_after = env
        .run(env.home(), ["events", "status", "--json"])
        .success();
    let after_json: serde_json::Value = serde_json::from_str(&stdout(&status_after))?;
    assert!(
        after_json["ingress"].get("tunnel").is_none(),
        "tunnel key must be omitted once unconfigured: {after_json}"
    );
    Ok(())
}
