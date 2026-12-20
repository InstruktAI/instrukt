//! Real-binary CLI integration scenarios for
//! `project/instrukt/spec/feature/runner/outbound-tunnel-ingress`.

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt as _;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use anyhow::{Context as _, Result};
use instrukt_core::config::GLOBAL_SCHEMA_VERSION;

use crate::common::{TestEnv, stderr, stdout};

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

struct MockReadyServer {
    port: u16,
    status: Arc<AtomicU16>,
    stop: Arc<AtomicBool>,
}

impl MockReadyServer {
    fn start(initial_status: u16) -> Result<Self> {
        let server = tiny_http::Server::http("127.0.0.1:0")
            .map_err(|e| anyhow::anyhow!("failed to start mock readiness server: {e}"))?;
        let port = server
            .server_addr()
            .to_ip()
            .context("mock readiness server address is not IP")?
            .port();
        let status = Arc::new(AtomicU16::new(initial_status));
        let stop = Arc::new(AtomicBool::new(false));
        let status_clone = status.clone();
        let stop_clone = stop.clone();

        thread::spawn(move || {
            while !stop_clone.load(Ordering::Relaxed) {
                let Ok(Some(req)) = server.recv_timeout(Duration::from_millis(20)) else {
                    continue;
                };
                let code = status_clone.load(Ordering::Relaxed);
                let body = if code == 200 {
                    "{\"status\":200,\"readyConnections\":4}\n"
                } else {
                    "{\"status\":503,\"readyConnections\":0}\n"
                };
                let _ = req.respond(tiny_http::Response::from_string(body).with_status_code(code));
            }
        });

        Ok(Self { port, status, stop })
    }
}

impl Drop for MockReadyServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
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
    let ready = MockReadyServer::start(200)?;
    let mut env = TestEnv::new();

    let state_dir = env.path("docker-stub-state");
    std::fs::create_dir_all(&state_dir)?;
    let docker_log = state_dir.join("docker.log");
    let container_json = state_dir.join("container.json");
    let docker_stub = env.path("fake-docker");

    let stub_script = format!(
        r#"#!/bin/sh
set -eu
LOG="{log}"
STATE="{state}"
printf '%s\n' "$*" >> "$LOG"
cmd="${{1:-}}"
shift || true
case "$cmd" in
  inspect)
    if [ ! -f "$STATE" ]; then
      echo "Error: No such object: ${{1:-}}" >&2
      exit 1
    fi
    cat "$STATE"
    ;;
  run)
    img=""
    port=""
    hash=""
    home=""
    while [ "$#" -gt 0 ]; do
      case "$1" in
        --label)
          shift
          case "$1" in
            instrukt.home=*) home="${{1#instrukt.home=}}" ;;
            instrukt.tunnel.image=*) img="${{1#instrukt.tunnel.image=}}" ;;
            instrukt.tunnel.metrics_port=*) port="${{1#instrukt.tunnel.metrics_port=}}" ;;
            instrukt.tunnel.token_sha256=*) hash="${{1#instrukt.tunnel.token_sha256=}}" ;;
          esac
          ;;
        -*)
          if [ "$1" = "--name" ] || [ "$1" = "--restart" ] || [ "$1" = "--network" ] || [ "$1" = "--user" ] || [ "$1" = "--cap-drop" ] || [ "$1" = "--security-opt" ] || [ "$1" = "--mount" ]; then
            shift
          fi
          ;;
        *)
          break
          ;;
      esac
      shift || true
    done
    cat > "$STATE" <<EOF
[{{"State":{{"Running":true}},"Config":{{"Labels":{{"instrukt.managed":"true","instrukt.resource":"tunnel","instrukt.home":"$home","instrukt.tunnel.image":"$img","instrukt.tunnel.metrics_port":"$port","instrukt.tunnel.token_sha256":"$hash"}}}}}}]
EOF
    ;;
  rm)
    rm -f "$STATE"
    ;;
  start)
    if [ ! -f "$STATE" ]; then
      echo "Error: No such container" >&2
      exit 1
    fi
    sed 's/"Running":false/"Running":true/g' "$STATE" > "$STATE.tmp" && mv "$STATE.tmp" "$STATE"
    ;;
  *)
    echo "unsupported stub command: $cmd" >&2
    exit 1
    ;;
esac
"#,
        log = docker_log.display(),
        state = container_json.display()
    );
    std::fs::write(&docker_stub, stub_script)?;
    std::fs::set_permissions(&docker_stub, std::fs::Permissions::from_mode(0o700))?;
    env.set_env(
        "INSTRUKT_DOCKER_BIN",
        docker_stub.to_str().context("non-utf8 docker stub path")?,
    );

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
        "schema_version: {GLOBAL_SCHEMA_VERSION}\ningress:\n  computer: {machine_id}\n  port: 8787\n  url: https://in-acme.example.com\n  tunnel:\n    token: ${{CLOUDFLARE_TUNNEL_TOKEN}}\n    metrics_port: {}\n",
        ready.port
    );
    std::fs::write(home_dir.join("instrukt.yaml"), &global_yaml)?;

    // 1. Converge tunnel container with `instrukt install --module events`.
    let install_out = env
        .run(env.home(), ["install", "--module", "events"])
        .success();
    assert!(!stdout(&install_out).contains(token_v1));
    assert!(!stderr(&install_out).contains(token_v1));

    // Verify Docker invocation never carried token in args or env and opened zero ports.
    let log_text = std::fs::read_to_string(&docker_log)?;
    assert!(
        !log_text.contains(token_v1),
        "token leaked into docker args"
    );
    assert!(log_text.contains("--restart unless-stopped"));
    assert!(log_text.contains("--network host"));
    assert!(log_text.contains("--read-only"));
    assert!(log_text.contains("--cap-drop ALL"));
    assert!(log_text.contains("--security-opt no-new-privileges:true"));
    assert!(log_text.contains("--token-file /run/cloudflared/token"));
    assert!(log_text.contains(&format!("--metrics 127.0.0.1:{}", ready.port)));
    assert!(!log_text.contains("--publish"));
    assert!(!log_text.contains("--env-file"));

    // Verify 0600 single-token file exists inside state/.
    let token_file = home_dir.join("state/tunnel.token");
    assert_eq!(std::fs::read_to_string(&token_file)?.trim(), token_v1);
    assert_eq!(
        std::fs::metadata(&token_file)?.permissions().mode() & 0o777,
        0o600
    );

    // 2. Check healthy status, idempotent repeat `install` (no recreation), and `install --check`.
    env.run(env.home(), ["install", "--module", "events", "--check"])
        .success();
    env.run(env.home(), ["install", "--module", "events"])
        .success();
    let log_after_repeat = std::fs::read_to_string(&docker_log)?;
    assert!(
        !log_after_repeat.contains("rm -f"),
        "repeat install must reuse running tunnel container without recreation"
    );
    let status_ok = env
        .run(env.home(), ["events", "status", "--json"])
        .success();
    let status_text = stdout(&status_ok);
    assert!(!status_text.contains(token_v1));
    let status_json: serde_json::Value = serde_json::from_str(&status_text)?;
    assert_eq!(status_json["ingress"]["tunnel"]["state"], "ready");
    assert_eq!(status_json["ingress"]["tunnel"]["ready"], true);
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
    ready.status.store(503, Ordering::Relaxed);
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
    assert_eq!(bad_json["ingress"]["tunnel"]["ready"], false);

    // 4. Simulate stopped container (e.g. quiesced migration).
    let stopped_json =
        std::fs::read_to_string(&container_json)?.replace("\"Running\":true", "\"Running\":false");
    std::fs::write(&container_json, stopped_json)?;
    let status_stopped = env
        .run(env.home(), ["events", "status", "--json"])
        .success();
    let stopped_json_val: serde_json::Value = serde_json::from_str(&stdout(&status_stopped))?;
    assert_eq!(stopped_json_val["ingress"]["tunnel"]["state"], "stopped");
    assert_eq!(
        stopped_json_val["ingress"]["tunnel"]["container_running"],
        false
    );

    // 4b. Rotate token (simulating graduation or key rotation): `install` recreates container.
    let token_v2 = "TUNNEL-SECRET-VALUE-V2-GRADUATED";
    std::fs::write(
        home_dir.join("secrets.env"),
        format!("CLOUDFLARE_TUNNEL_TOKEN={token_v2}\n"),
    )?;
    std::fs::set_permissions(
        home_dir.join("secrets.env"),
        std::fs::Permissions::from_mode(0o600),
    )?;
    ready.status.store(200, Ordering::Relaxed);
    let rotated = env
        .run(env.home(), ["install", "--module", "events"])
        .success();
    assert!(!stdout(&rotated).contains(token_v2));
    assert!(!stderr(&rotated).contains(token_v2));
    assert_eq!(std::fs::read_to_string(&token_file)?.trim(), token_v2);
    let log_after_rotate = std::fs::read_to_string(&docker_log)?;
    assert!(!log_after_rotate.contains(token_v2));
    assert!(log_after_rotate.contains("rm -f instrukt-tunnel-"));

    // Verify `config validate --global` and `config get --global` stay clean and secret-free.
    env.run(env.home(), ["config", "validate", "--global"])
        .success();
    let shown = env.run(env.home(), ["config", "get", "--global"]).success();
    assert!(!stdout(&shown).contains(token_v2));
    assert!(stdout(&shown).contains("${CLOUDFLARE_TUNNEL_TOKEN}"));

    // 5. Removing `ingress.tunnel` withdraws container and token file cleanly.
    std::fs::write(
        home_dir.join("instrukt.yaml"),
        format!("schema_version: {GLOBAL_SCHEMA_VERSION}\ningress:\n  computer: {machine_id}\n"),
    )?;
    env.run(env.home(), ["install", "--module", "events"])
        .success();
    assert!(!container_json.exists(), "container should be withdrawn");
    assert!(!token_file.exists(), "tunnel.token should be withdrawn");
    Ok(())
}
