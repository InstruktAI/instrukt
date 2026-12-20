//! Metered Cloudflare v4 API client for operator-side company tunnel
//! provisioning and revocation (`project/instrukt/spec/feature/runner/outbound-tunnel-ingress`,
//! `project/instrukt/adr/0012-direct-cloudflare-tunnel-rest-client`).

use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use instrukt_core::config::{Env, SecretValue};
use instrukt_core::fsx;
use instrukt_outside::http::{
    ClientConfig, build_direct_single_send_client, origin_scope, read_bounded_body, send_metered,
};
use instrukt_outside::{CallKey, CallMeter, ChargeRule};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use url::Url;

use super::_routes::{
    ConnectorRoute, IngressRule, merge_ingress_rules, parse_connector_path_regex, resolve_hostname,
    tunnel_name_for_company, validate_connector_routes, validate_port,
};
use super::{
    DnsAction, ProvisionRequest, ProvisionResult, RevokeRequest, RevokeResult, TunnelError,
};

/// Environment variable overriding the Cloudflare API base URL for local tests.
/// Only loopback HTTP URLs (`http://127.0.0.1`, `http://localhost`, `http://[::1]`)
/// are admitted.
pub const CLOUDFLARE_API_URL_ENV: &str = "INSTRUKT_CLOUDFLARE_API_URL";

/// Operator Cloudflare API token environment variable (never stored inside guests).
pub const CLOUDFLARE_API_TOKEN_ENV: &str = "CLOUDFLARE_API_TOKEN";

/// Operator Cloudflare account identifier environment variable.
pub const CLOUDFLARE_ACCOUNT_ID_ENV: &str = "CLOUDFLARE_ACCOUNT_ID";

const CLOUDFLARE_API_BASE: &str = "https://api.cloudflare.com/client/v4";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_API_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Deserialize)]
struct CfEnvelope<T> {
    success: bool,
    result: Option<T>,
    #[serde(default)]
    errors: Vec<CfErrorEntry>,
}

#[derive(Deserialize)]
struct CfErrorEntry {
    #[serde(default)]
    code: i64,
}

#[derive(Deserialize)]
struct CfZone {
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct CfTunnel {
    id: String,
    name: String,
    #[serde(default)]
    remote_config: Option<bool>,
    #[serde(default)]
    config_src: Option<String>,
}

#[derive(Deserialize)]
struct CfTunnelConfigResponse {
    #[serde(default)]
    config: Option<CfTunnelConfigBody>,
}

#[derive(Deserialize, Serialize)]
struct CfTunnelConfigBody {
    #[serde(default)]
    ingress: Option<Vec<IngressRule>>,
}

#[derive(Deserialize)]
struct CfDnsRecord {
    id: String,
    #[serde(rename = "type")]
    record_type: String,
    name: String,
    content: String,
    #[serde(default)]
    proxied: bool,
}

struct CloudflareClient {
    http: reqwest::Client,
    base_url: String,
    account_id: String,
    token: SecretValue,
    meter: CallMeter,
    call_key: CallKey,
}

impl CloudflareClient {
    fn from_env(env: &Env, meter: CallMeter, caller: &str) -> Result<Self, TunnelError> {
        let base_url = resolve_api_base(env)?;
        let token_raw = env
            .get(CLOUDFLARE_API_TOKEN_ENV)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                TunnelError::MissingCredential(format!(
                    "`{CLOUDFLARE_API_TOKEN_ENV}` is not set in the operator environment"
                ))
            })?;
        let account_id = env
            .get(CLOUDFLARE_ACCOUNT_ID_ENV)
            .map(str::trim)
            .filter(|v| {
                !v.is_empty()
                    && v.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            })
            .ok_or_else(|| {
                TunnelError::MissingCredential(format!(
                    "`{CLOUDFLARE_ACCOUNT_ID_ENV}` is missing or invalid in the operator environment"
                ))
            })?
            .to_owned();

        let http = build_direct_single_send_client(&ClientConfig {
            connect_timeout: CONNECT_TIMEOUT,
            request_timeout: REQUEST_TIMEOUT,
            user_agent: "instrukt".to_owned(),
            follow_redirects: false,
        })
        .map_err(|_| TunnelError::Transport("failed to construct HTTP client".into()))?;

        let call_key = CallKey::new("cloudflare", origin_scope(&base_url), caller);
        Ok(Self {
            http,
            base_url,
            account_id,
            token: SecretValue::new(token_raw.to_owned()),
            meter,
            call_key,
        })
    }

    async fn request_json<T: for<'de> Deserialize<'de>>(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&serde_json::Value>,
        operation: &'static str,
    ) -> Result<Option<T>, TunnelError> {
        let url = format!("{}{}", self.base_url, path);
        let mut req = self
            .http
            .request(method, &url)
            .bearer_auth(self.token.expose());
        if !query.is_empty() {
            req = req.query(query);
        }
        if let Some(payload) = body {
            req = req.json(payload);
        }
        let response = send_metered(req, &self.meter, &self.call_key, ChargeRule::Cloudflare)
            .await
            .map_err(|_| {
                TunnelError::Transport(format!("Cloudflare {operation}: request failed"))
            })?;
        let status = response.status().as_u16();
        let bytes = read_bounded_body(response, MAX_API_RESPONSE_BYTES)
            .await
            .map_err(|_| {
                TunnelError::Transport(format!(
                    "Cloudflare {operation}: unreadable or oversized HTTP response (status {status})"
                ))
            })?;
        let parsed: Result<CfEnvelope<T>, _> = serde_json::from_slice(&bytes);
        match parsed {
            Ok(envelope) if (200..300).contains(&status) && envelope.success => Ok(envelope.result),
            Ok(envelope) => {
                let codes: Vec<String> = envelope
                    .errors
                    .iter()
                    .filter(|e| e.code != 0)
                    .map(|e| e.code.to_string())
                    .collect();
                let detail = if codes.is_empty() {
                    format!("Cloudflare {operation} rejected (HTTP {status})")
                } else {
                    format!(
                        "Cloudflare {operation} rejected (HTTP {status}, error codes: {})",
                        codes.join(", ")
                    )
                };
                Err(TunnelError::Api { status, detail })
            }
            Err(_) => Err(TunnelError::Api {
                status,
                detail: format!(
                    "Cloudflare {operation} returned malformed JSON response (HTTP {status})"
                ),
            }),
        }
    }

    async fn resolve_zone_id(&self, zone: &str) -> Result<String, TunnelError> {
        let zones: Vec<CfZone> = self
            .request_json(
                Method::GET,
                "/zones",
                &[("name", zone), ("account.id", &self.account_id)],
                None,
                "zone lookup",
            )
            .await?
            .unwrap_or_default();
        let matching: Vec<CfZone> = zones
            .into_iter()
            .filter(|z| z.name.eq_ignore_ascii_case(zone))
            .collect();
        match matching.len() {
            1 => Ok(matching[0].id.clone()),
            0 => Err(TunnelError::ResourceConflict(format!(
                "zone `{zone}` not found in the configured Cloudflare account"
            ))),
            _ => Err(TunnelError::ResourceConflict(format!(
                "ambiguous zone lookup for `{zone}` in the configured Cloudflare account"
            ))),
        }
    }

    async fn find_company_tunnel(
        &self,
        tunnel_name: &str,
    ) -> Result<Option<CfTunnel>, TunnelError> {
        let path = format!("/accounts/{}/cfd_tunnel", self.account_id);
        let tunnels: Vec<CfTunnel> = self
            .request_json(
                Method::GET,
                &path,
                &[("name", tunnel_name), ("is_deleted", "false")],
                None,
                "tunnel lookup",
            )
            .await?
            .unwrap_or_default();
        let matching: Vec<CfTunnel> = tunnels
            .into_iter()
            .filter(|t| t.name == tunnel_name)
            .collect();
        match matching.len() {
            0 => Ok(None),
            1 => {
                let tunnel = &matching[0];
                let remotely_managed = match tunnel.config_src.as_deref() {
                    Some("cloudflare") => true,
                    Some(_) => false,
                    None => tunnel.remote_config == Some(true),
                };
                if !remotely_managed {
                    return Err(TunnelError::ResourceConflict(format!(
                        "existing tunnel `{tunnel_name}` is not remotely managed by Cloudflare; refusing to modify it"
                    )));
                }
                Ok(matching.into_iter().next())
            }
            _ => Err(TunnelError::ResourceConflict(format!(
                "multiple active tunnels match `{tunnel_name}`; refusing ambiguous update"
            ))),
        }
    }

    async fn create_company_tunnel(&self, tunnel_name: &str) -> Result<CfTunnel, TunnelError> {
        let path = format!("/accounts/{}/cfd_tunnel", self.account_id);
        let payload = serde_json::json!({
            "name": tunnel_name,
            "config_src": "cloudflare",
        });
        self.request_json(Method::POST, &path, &[], Some(&payload), "tunnel create")
            .await?
            .ok_or_else(|| TunnelError::Api {
                status: 500,
                detail: "Cloudflare tunnel create returned empty result".into(),
            })
    }

    async fn read_tunnel_ingress(&self, tunnel_id: &str) -> Result<Vec<IngressRule>, TunnelError> {
        let path = format!(
            "/accounts/{}/cfd_tunnel/{tunnel_id}/configurations",
            self.account_id
        );
        let result: Option<CfTunnelConfigResponse> = self
            .request_json(Method::GET, &path, &[], None, "tunnel config read")
            .await?;
        Ok(result
            .and_then(|r| r.config)
            .and_then(|c| c.ingress)
            .unwrap_or_default())
    }

    async fn write_tunnel_ingress(
        &self,
        tunnel_id: &str,
        rules: &[IngressRule],
    ) -> Result<(), TunnelError> {
        let path = format!(
            "/accounts/{}/cfd_tunnel/{tunnel_id}/configurations",
            self.account_id
        );
        let payload = serde_json::json!({
            "config": {
                "ingress": rules,
            }
        });
        let _: Option<serde_json::Value> = self
            .request_json(
                Method::PUT,
                &path,
                &[],
                Some(&payload),
                "tunnel config write",
            )
            .await?;
        Ok(())
    }

    async fn fetch_tunnel_token(&self, tunnel_id: &str) -> Result<SecretValue, TunnelError> {
        let path = format!("/accounts/{}/cfd_tunnel/{tunnel_id}/token", self.account_id);
        let token: String = self
            .request_json(Method::GET, &path, &[], None, "tunnel token fetch")
            .await?
            .filter(|s: &String| !s.trim().is_empty())
            .ok_or_else(|| TunnelError::Api {
                status: 500,
                detail: "Cloudflare tunnel token fetch returned empty token".into(),
            })?;
        Ok(SecretValue::new(token))
    }

    async fn list_dns_records(
        &self,
        zone_id: &str,
        hostname: &str,
    ) -> Result<Vec<CfDnsRecord>, TunnelError> {
        let path = format!("/zones/{zone_id}/dns_records");
        let records: Vec<CfDnsRecord> = self
            .request_json(
                Method::GET,
                &path,
                &[("name", hostname)],
                None,
                "DNS lookup",
            )
            .await?
            .unwrap_or_default();
        Ok(records
            .into_iter()
            .filter(|r| r.name.eq_ignore_ascii_case(hostname))
            .collect())
    }

    async fn reconcile_cname(
        &self,
        zone_id: &str,
        hostname: &str,
        tunnel_id: &str,
    ) -> Result<DnsAction, TunnelError> {
        let target = format!("{tunnel_id}.cfargotunnel.com");
        let existing = self.list_dns_records(zone_id, hostname).await?;
        if existing.is_empty() {
            let path = format!("/zones/{zone_id}/dns_records");
            let payload = serde_json::json!({
                "type": "CNAME",
                "name": hostname,
                "content": target,
                "proxied": true,
                "ttl": 1,
            });
            let _: Option<serde_json::Value> = self
                .request_json(Method::POST, &path, &[], Some(&payload), "DNS create")
                .await?;
            return Ok(DnsAction::Created);
        }
        if existing.len() > 1 {
            return Err(TunnelError::ResourceConflict(format!(
                "multiple DNS records already exist for `{hostname}`; refusing ambiguous update"
            )));
        }
        let record = &existing[0];
        if !record.record_type.eq_ignore_ascii_case("CNAME")
            || !record.content.eq_ignore_ascii_case(&target)
        {
            return Err(TunnelError::ResourceConflict(format!(
                "existing DNS record for `{hostname}` does not point to this company tunnel; refusing to overwrite foreign record"
            )));
        }
        if record.proxied {
            return Ok(DnsAction::Unchanged);
        }
        let path = format!("/zones/{zone_id}/dns_records/{}", record.id);
        let payload = serde_json::json!({ "proxied": true });
        let _: Option<serde_json::Value> = self
            .request_json(Method::PATCH, &path, &[], Some(&payload), "DNS update")
            .await?;
        Ok(DnsAction::Updated)
    }

    async fn delete_dns_record(&self, zone_id: &str, record_id: &str) -> Result<(), TunnelError> {
        let path = format!("/zones/{zone_id}/dns_records/{record_id}");
        let _: Option<serde_json::Value> = self
            .request_json(Method::DELETE, &path, &[], None, "DNS delete")
            .await?;
        Ok(())
    }

    async fn clear_tunnel_connections(&self, tunnel_id: &str) -> Result<(), TunnelError> {
        let path = format!(
            "/accounts/{}/cfd_tunnel/{tunnel_id}/connections",
            self.account_id
        );
        let _: Option<serde_json::Value> = self
            .request_json(
                Method::DELETE,
                &path,
                &[],
                None,
                "tunnel connections cleanup",
            )
            .await?;
        Ok(())
    }

    async fn delete_tunnel(&self, tunnel_id: &str) -> Result<(), TunnelError> {
        let path = format!("/accounts/{}/cfd_tunnel/{tunnel_id}", self.account_id);
        let _: Option<serde_json::Value> = self
            .request_json(Method::DELETE, &path, &[], None, "tunnel delete")
            .await?;
        Ok(())
    }
}

fn resolve_api_base(env: &Env) -> Result<String, TunnelError> {
    let Some(override_url) = env
        .get(CLOUDFLARE_API_URL_ENV)
        .map(str::trim)
        .filter(|v| !v.is_empty())
    else {
        return Ok(CLOUDFLARE_API_BASE.to_owned());
    };
    let parsed = Url::parse(override_url).map_err(|_| {
        TunnelError::InvalidEndpoint(format!(
            "`{CLOUDFLARE_API_URL_ENV}` must be a loopback HTTP URL (http://127.0.0.1, http://localhost, or http://[::1])"
        ))
    })?;
    let host_ok = matches!(
        parsed.host_str(),
        Some("127.0.0.1" | "localhost" | "[::1]" | "::1")
    );
    if parsed.scheme() != "http"
        || !host_ok
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(TunnelError::InvalidEndpoint(format!(
            "`{CLOUDFLARE_API_URL_ENV}` may only name a loopback HTTP address (http://127.0.0.1, http://localhost, or http://[::1]); unset it to reach Cloudflare"
        )));
    }
    Ok(override_url.trim_end_matches('/').to_owned())
}

fn precheck_token_out(path: &Path) -> Result<(), TunnelError> {
    if path.as_os_str().is_empty() {
        return Err(TunnelError::InvalidInput(
            "token output path must not be empty".into(),
        ));
    }
    let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return Err(TunnelError::InvalidInput(format!(
            "token output path `{}` must have an existing parent directory",
            path.display()
        )));
    };
    if !parent.is_dir() {
        return Err(TunnelError::InvalidInput(format!(
            "token output parent directory `{}` does not exist",
            parent.display()
        )));
    }
    if path.symlink_metadata().is_ok() {
        return Err(TunnelError::InvalidInput(format!(
            "token output path `{}` already exists; remove it or omit `--token-out` for route-only updates",
            path.display()
        )));
    }
    Ok(())
}

fn write_token_exclusively(path: &Path, token: &SecretValue) -> Result<(), TunnelError> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = fsx::open(&options, path).map_err(|error| TunnelError::TokenWrite {
        path: path.to_path_buf(),
        detail: error.to_string(),
    })?;
    file.write_all(token.expose().as_bytes())
        .and_then(|()| file.write_all(b"\n"))
        .and_then(|()| file.sync_all())
        .map_err(|error| TunnelError::TokenWrite {
            path: path.to_path_buf(),
            detail: error.to_string(),
        })?;
    Ok(())
}

/// Provisions or idempotently reconciles a company's remotely managed
/// Cloudflare Tunnel, fail-closed loopback ingress rules, and proxied CNAME.
pub fn provision(
    req: &ProvisionRequest,
    env: &Env,
    meter: &CallMeter,
) -> Result<ProvisionResult, TunnelError> {
    // 1. Validate every input and route strictly BEFORE any API call.
    let hostname = resolve_hostname(&req.company, &req.zone, req.hostname.as_deref())?;
    let receiver_port = validate_port(req.receiver_port, "receiver port")?;
    validate_connector_routes(&req.routes)?;
    if let Some(path) = &req.token_out {
        precheck_token_out(path)?;
    }
    let tunnel_name = tunnel_name_for_company(&req.company);

    let client = CloudflareClient::from_env(env, meter.clone(), "ingress.provision")?;

    instrukt_outside::runtime::block_on(async {
        let zone_id = client.resolve_zone_id(&req.zone).await?;
        let (tunnel, tunnel_created) = match client.find_company_tunnel(&tunnel_name).await? {
            Some(existing) => (existing, false),
            None => (client.create_company_tunnel(&tunnel_name).await?, true),
        };
        let existing_rules = client.read_tunnel_ingress(&tunnel.id).await?;
        let (merged_rules, config_updated) =
            merge_ingress_rules(&hostname, receiver_port, &req.routes, &existing_rules)?;
        if config_updated {
            client
                .write_tunnel_ingress(&tunnel.id, &merged_rules)
                .await?;
        }
        let dns_action = client
            .reconcile_cname(&zone_id, &hostname, &tunnel.id)
            .await?;

        let token_written_to: Option<PathBuf> = if let Some(path) = &req.token_out {
            let token = client.fetch_tunnel_token(&tunnel.id).await?;
            write_token_exclusively(path, &token)?;
            Some(path.clone())
        } else {
            None
        };

        let routes: Vec<ConnectorRoute> = merged_rules
            .iter()
            .filter_map(|rule| {
                let path = rule.path.as_deref()?;
                let prefix = parse_connector_path_regex(path)?;
                let port: u16 = rule
                    .service
                    .strip_prefix("http://127.0.0.1:")?
                    .parse()
                    .ok()?;
                Some(ConnectorRoute { prefix, port })
            })
            .collect();

        Ok(ProvisionResult {
            company: req.company.clone(),
            zone: req.zone.clone(),
            hostname,
            tunnel_id: tunnel.id,
            tunnel_name,
            tunnel_created,
            config_updated,
            dns_action,
            receiver_port,
            routes,
            token_written_to,
        })
    })
    .map_err(|error| TunnelError::Transport(format!("async runtime unavailable: {error}")))?
}

/// Revokes a company's Cloudflare Tunnel and matching proxied CNAME, leaving
/// all other companies' tunnels and DNS records untouched.
pub fn revoke(
    req: &RevokeRequest,
    env: &Env,
    meter: &CallMeter,
) -> Result<RevokeResult, TunnelError> {
    let hostname = resolve_hostname(&req.company, &req.zone, req.hostname.as_deref())?;
    let tunnel_name = tunnel_name_for_company(&req.company);
    let client = CloudflareClient::from_env(env, meter.clone(), "ingress.revoke")?;

    instrukt_outside::runtime::block_on(async {
        let zone_id = client.resolve_zone_id(&req.zone).await?;
        let tunnel = client.find_company_tunnel(&tunnel_name).await?;
        let records = client.list_dns_records(&zone_id, &hostname).await?;

        let mut dns_deleted = false;
        let mut connections_cleared = false;
        let mut tunnel_deleted = false;
        let mut tunnel_id = None;

        if let Some(tunnel) = tunnel {
            let expected_target = format!("{}.cfargotunnel.com", tunnel.id);
            for record in &records {
                if !record.record_type.eq_ignore_ascii_case("CNAME")
                    || !record.content.eq_ignore_ascii_case(&expected_target)
                {
                    return Err(TunnelError::ResourceConflict(format!(
                        "DNS record for `{hostname}` does not match tunnel `{tunnel_name}`; refusing to delete foreign record"
                    )));
                }
            }
            for record in &records {
                client.delete_dns_record(&zone_id, &record.id).await?;
                dns_deleted = true;
            }
            client.clear_tunnel_connections(&tunnel.id).await?;
            connections_cleared = true;
            client.delete_tunnel(&tunnel.id).await?;
            tunnel_deleted = true;
            tunnel_id = Some(tunnel.id);
        } else if !records.is_empty() {
            return Err(TunnelError::ResourceConflict(format!(
                "tunnel `{tunnel_name}` was not found while DNS record(s) still exist for `{hostname}`; verify ownership before deleting manually"
            )));
        }

        Ok(RevokeResult {
            company: req.company.clone(),
            zone: req.zone.clone(),
            hostname,
            tunnel_name,
            tunnel_id,
            dns_deleted,
            connections_cleared,
            tunnel_deleted,
        })
    })
    .map_err(|error| TunnelError::Transport(format!("async runtime unavailable: {error}")))?
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use std::thread;

    use super::*;

    #[derive(Default)]
    struct MockCfState {
        requests: Vec<(String, String)>,
        tunnels: HashMap<String, (String, String, Vec<IngressRule>, bool)>, // id -> (name, token, rules, connections_cleared)
        dns: HashMap<String, (String, String, String, bool)>, // id -> (type, name, content, proxied)
        next_id: u64,
    }

    fn start_mock_cf(
        state: Arc<Mutex<MockCfState>>,
    ) -> (String, Arc<std::sync::atomic::AtomicBool>) {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_flag = stop.clone();
        thread::spawn(move || {
            while !stop_flag.load(std::sync::atomic::Ordering::Relaxed) {
                let Ok(Some(mut req)) = server.recv_timeout(Duration::from_millis(20)) else {
                    continue;
                };
                let method = req.method().as_str().to_owned();
                let url = req.url().to_owned();
                let mut body_text = String::new();
                let _ = req.as_reader().read_to_string(&mut body_text);
                let body_json: serde_json::Value =
                    serde_json::from_str(&body_text).unwrap_or(serde_json::Value::Null);

                let (status, resp) = {
                    let mut st = state.lock().unwrap();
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
                    } else if method == "GET" && url.starts_with("/accounts/acct-1/cfd_tunnel?") {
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
                    } else if method == "POST" && url == "/accounts/acct-1/cfd_tunnel" {
                        st.next_id += 1;
                        let id = format!("tun-{}", st.next_id);
                        let name = body_json["name"].as_str().unwrap().to_owned();
                        let token = format!("mock-token-for-{name}");
                        st.tunnels
                            .insert(id.clone(), (name.clone(), token, Vec::new(), false));
                        (
                            200,
                            serde_json::json!({
                                "success": true,
                                "result": {"id": id, "name": name, "remote_config": true, "config_src": "cloudflare"},
                                "errors": []
                            }),
                        )
                    } else if method == "GET" && url.ends_with("/configurations") {
                        let tid = url.split('/').nth(4).unwrap();
                        let rules = st
                            .tunnels
                            .get(tid)
                            .map(|(_, _, r, _)| r.clone())
                            .unwrap_or_default();
                        (
                            200,
                            serde_json::json!({
                                "success": true,
                                "result": {"config": {"ingress": rules}},
                                "errors": []
                            }),
                        )
                    } else if method == "PUT" && url.ends_with("/configurations") {
                        let tid = url.split('/').nth(4).unwrap().to_owned();
                        let rules: Vec<IngressRule> =
                            serde_json::from_value(body_json["config"]["ingress"].clone()).unwrap();
                        if let Some(entry) = st.tunnels.get_mut(&tid) {
                            entry.2 = rules;
                        }
                        (
                            200,
                            serde_json::json!({"success": true, "result": {}, "errors": []}),
                        )
                    } else if method == "GET" && url.ends_with("/token") {
                        let tid = url.split('/').nth(4).unwrap();
                        let tok = st.tunnels.get(tid).map(|(_, t, _, _)| t.clone()).unwrap();
                        (
                            200,
                            serde_json::json!({"success": true, "result": tok, "errors": []}),
                        )
                    } else if method == "DELETE" && url.ends_with("/connections") {
                        let tid = url.split('/').nth(4).unwrap().to_owned();
                        if let Some(entry) = st.tunnels.get_mut(&tid) {
                            entry.3 = true;
                        }
                        (
                            200,
                            serde_json::json!({"success": true, "result": null, "errors": []}),
                        )
                    } else if method == "DELETE" && url.starts_with("/accounts/acct-1/cfd_tunnel/")
                    {
                        let tid = url.split('/').nth(4).unwrap().to_owned();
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
                                serde_json::json!({"id": id, "type": t, "name": n, "content": c, "proxied": p})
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
                                body_json["type"].as_str().unwrap().to_owned(),
                                body_json["name"].as_str().unwrap().to_owned(),
                                body_json["content"].as_str().unwrap().to_owned(),
                                body_json["proxied"].as_bool().unwrap(),
                            ),
                        );
                        (
                            200,
                            serde_json::json!({"success": true, "result": {"id": id}, "errors": []}),
                        )
                    } else if method == "DELETE" && url.starts_with("/zones/zone-1/dns_records/") {
                        let did = url.split('/').nth(4).unwrap().to_owned();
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
                let response = tiny_http::Response::from_string(resp.to_string())
                    .with_status_code(status)
                    .with_header(
                        tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap(),
                    );
                let _ = req.respond(response);
            }
        });
        (format!("http://{addr}"), stop)
    }

    fn test_env(api_url: &str) -> Env {
        Env::from_pairs([
            (CLOUDFLARE_API_URL_ENV, api_url),
            (CLOUDFLARE_API_TOKEN_ENV, "cf-operator-secret"),
            (CLOUDFLARE_ACCOUNT_ID_ENV, "acct-1"),
        ])
    }

    #[test]
    fn provision_reconciles_routes_writes_0600_token_and_revokes_isolated_company() {
        let state = Arc::new(Mutex::new(MockCfState::default()));
        let (url, stop) = start_mock_cf(state.clone());
        let env = test_env(&url);
        let meter = CallMeter::new();
        let dir = tempfile::tempdir().unwrap();
        let acme_token = dir.path().join("acme.token");

        // Provision acme with token output.
        let res = provision(
            &ProvisionRequest {
                company: "acme".into(),
                zone: "example.com".into(),
                hostname: None,
                receiver_port: 8787,
                routes: vec![],
                token_out: Some(acme_token.clone()),
            },
            &env,
            &meter,
        )
        .unwrap();
        assert!(res.tunnel_created);
        assert!(res.config_updated);
        assert_eq!(res.dns_action, DnsAction::Created);
        assert_eq!(res.hostname, "in-acme.example.com");
        assert_eq!(
            std::fs::read_to_string(&acme_token).unwrap().trim(),
            "mock-token-for-instrukt-company-acme"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&acme_token).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        // Serialized result must never contain the token.
        let serialized = serde_json::to_string(&res).unwrap();
        assert!(!serialized.contains("mock-token-for-instrukt-company-acme"));

        // Provision beta alongside acme to test isolation.
        let beta = provision(
            &ProvisionRequest {
                company: "beta".into(),
                zone: "example.com".into(),
                hostname: None,
                receiver_port: 8787,
                routes: vec![ConnectorRoute::parse_spec("/chat=8790").unwrap()],
                token_out: None,
            },
            &env,
            &meter,
        )
        .unwrap();
        assert_eq!(beta.routes.len(), 1);
        assert_eq!(beta.routes[0].prefix, "/chat");

        // Idempotent route-only update on acme (omitting token_out does not fetch /token).
        let before_reqs = state.lock().unwrap().requests.len();
        let res2 = provision(
            &ProvisionRequest {
                company: "acme".into(),
                zone: "example.com".into(),
                hostname: None,
                receiver_port: 8787,
                routes: vec![],
                token_out: None,
            },
            &env,
            &meter,
        )
        .unwrap();
        assert!(!res2.tunnel_created);
        assert!(!res2.config_updated);
        assert_eq!(res2.dns_action, DnsAction::Unchanged);
        {
            let st = state.lock().unwrap();
            let new_reqs = &st.requests[before_reqs..];
            assert!(!new_reqs.iter().any(|(_, u)| u.ends_with("/token")));
            assert!(
                !new_reqs
                    .iter()
                    .any(|(m, u)| m == "PUT" && u.ends_with("/configurations"))
            );
        }

        // Revoke acme: removes acme DNS + tunnel, leaves beta intact.
        let rev = revoke(
            &RevokeRequest {
                company: "acme".into(),
                zone: "example.com".into(),
                hostname: None,
            },
            &env,
            &meter,
        )
        .unwrap();
        assert!(rev.dns_deleted);
        assert!(rev.connections_cleared);
        assert!(rev.tunnel_deleted);
        {
            let st = state.lock().unwrap();
            assert_eq!(st.tunnels.len(), 1);
            assert_eq!(st.dns.len(), 1);
            assert!(
                st.dns
                    .values()
                    .any(|(_, n, _, _)| n == "in-beta.example.com")
            );
        }

        // Invalid route fails BEFORE any HTTP call hits mock server.
        let count_before = state.lock().unwrap().requests.len();
        let bad = provision(
            &ProvisionRequest {
                company: "beta".into(),
                zone: "example.com".into(),
                hostname: None,
                receiver_port: 8787,
                routes: vec![ConnectorRoute {
                    prefix: "/hooks/inbound".into(),
                    port: 9000,
                }],
                token_out: None,
            },
            &env,
            &meter,
        );
        assert!(bad.is_err());
        assert_eq!(state.lock().unwrap().requests.len(), count_before);

        stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    #[test]
    fn non_loopback_api_override_is_rejected() {
        let env = test_env("https://evil.example.com/client/v4");
        let err = resolve_api_base(&env).unwrap_err();
        assert!(matches!(err, TunnelError::InvalidEndpoint(_)));
    }
}
