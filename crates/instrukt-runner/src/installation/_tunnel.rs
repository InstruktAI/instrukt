//! Guest-local outbound Cloudflare Tunnel container lifecycle
//! (`project/instrukt/spec/feature/runner/outbound-tunnel-ingress`,
//! `project/instrukt/spec/feature/runner/module-installation`).
//!
//! Docker with `--restart unless-stopped` is the sole tunnel supervisor on the
//! designated Linux ingress guest. The resolved tunnel token is written only to
//! a regenerable `0600` file (`<INSTRUKT_HOME>/state/tunnel.token`), bind-mounted
//! read-only at `/run/cloudflared/token` with matching container UID:GID, and
//! passed via `--token-file` — never via environment variables or CLI arguments.

use std::path::Path;
use std::time::Duration;

use instrukt_core::config::{Env, TunnelAdmission, TunnelConfig, inspect_global_tunnel};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::machine::existing_machine_id;
use instrukt_outside::http::{ClientConfig, build_direct_single_send_client, read_bounded_body};
use serde::Deserialize;
use sha2::{Digest as _, Sha256};

use super::{Disposition, Report, Request, ResourceKind};
use crate::process::Invocation;

/// Optional environment variable overriding the `docker` executable path for
/// deterministic testing.
pub const DOCKER_BIN_ENV: &str = "INSTRUKT_DOCKER_BIN";

const CONTAINER_TOKEN_MOUNT_PATH: &str = "/run/cloudflared/token";
const DOCKER_CMD_TIMEOUT: Duration = Duration::from_secs(30);
const READY_CONNECT_TIMEOUT: Duration = Duration::from_secs(1);
const READY_REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_READY_BODY_BYTES: usize = 4 * 1024;

const LABEL_MANAGED: &str = "instrukt.managed";
const LABEL_RESOURCE: &str = "instrukt.resource";
const LABEL_HOME: &str = "instrukt.home";
const LABEL_IMAGE: &str = "instrukt.tunnel.image";
const LABEL_METRICS_PORT: &str = "instrukt.tunnel.metrics_port";
const LABEL_TOKEN_SHA256: &str = "instrukt.tunnel.token_sha256";

/// Deterministic, home-qualified Docker container name for this home's
/// outbound tunnel.
pub fn container_name(home: &Home) -> String {
    let digest = Sha256::digest(home.root().to_string_lossy().as_bytes());
    let short = hex::encode(&digest[..4]);
    format!("instrukt-tunnel-{short}")
}

fn docker_bin(env: &Env) -> String {
    env.get(DOCKER_BIN_ENV)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| "docker".to_owned())
}

fn platform_supported(env: &Env) -> bool {
    cfg!(target_os = "linux")
        || env
            .get(DOCKER_BIN_ENV)
            .is_some_and(|v| !v.trim().is_empty())
}

fn token_sha256_hex(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

#[derive(Debug, Deserialize)]
struct DockerInspectEntry {
    #[serde(rename = "State")]
    state: DockerState,
    #[serde(rename = "Config")]
    config: DockerConfig,
}

#[derive(Debug, Deserialize)]
struct DockerState {
    #[serde(rename = "Running", default)]
    running: bool,
}

#[derive(Debug, Deserialize)]
struct DockerConfig {
    #[serde(rename = "Labels", default)]
    labels: Option<std::collections::BTreeMap<String, String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ContainerInspection {
    Missing,
    Owned {
        running: bool,
        image: Option<String>,
        metrics_port: Option<String>,
        token_sha256: Option<String>,
    },
    Foreign,
    Unavailable(String),
}

fn inspect_container(home: &Home, env: &Env) -> ContainerInspection {
    let name = container_name(home);
    let bin = docker_bin(env);
    let result = match Invocation::program(&bin, &["inspect", &name]).run(DOCKER_CMD_TIMEOUT) {
        Ok(res) => res,
        Err(error) => {
            return ContainerInspection::Unavailable(format!(
                "cannot invoke `{bin}` to inspect tunnel container `{name}`: {error}"
            ));
        }
    };
    if !result.success {
        let stderr_lower = result.stderr.to_ascii_lowercase();
        if stderr_lower.contains("no such object")
            || stderr_lower.contains("no such container")
            || stderr_lower.contains("not found")
        {
            return ContainerInspection::Missing;
        }
        return ContainerInspection::Unavailable(format!(
            "`{bin} inspect {name}` failed: ensure the Docker daemon is running and accessible to this user"
        ));
    }
    let parsed: Result<Vec<DockerInspectEntry>, _> = serde_json::from_str(&result.stdout);
    let Ok(mut entries) = parsed else {
        return ContainerInspection::Unavailable(format!(
            "`{bin} inspect {name}` returned malformed JSON"
        ));
    };
    let Some(entry) = entries.pop() else {
        return ContainerInspection::Missing;
    };
    let labels = entry.config.labels.unwrap_or_default();
    let expected_home = home.root().to_string_lossy();
    let owned = labels.get(LABEL_MANAGED).map(String::as_str) == Some("true")
        && labels.get(LABEL_RESOURCE).map(String::as_str) == Some("tunnel")
        && labels.get(LABEL_HOME).map(String::as_str) == Some(expected_home.as_ref());
    if !owned {
        return ContainerInspection::Foreign;
    }
    ContainerInspection::Owned {
        running: entry.state.running,
        image: labels.get(LABEL_IMAGE).cloned(),
        metrics_port: labels.get(LABEL_METRICS_PORT).cloned(),
        token_sha256: labels.get(LABEL_TOKEN_SHA256).cloned(),
    }
}

fn token_file_matches(path: &Path, expected_sha256: &str) -> bool {
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    let trimmed = String::from_utf8_lossy(&bytes);
    if token_sha256_hex(trimmed.trim()) != expected_sha256 {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            if meta.file_type().is_symlink() || (meta.permissions().mode() & 0o777) != 0o600 {
                return false;
            }
        } else {
            return false;
        }
    }
    true
}

fn write_token_file(home: &Home, token: &str) -> anyhow::Result<()> {
    let path = home.tunnel_token_file();
    if let Some(parent) = path.parent() {
        fsx::create_dir_all(parent)?;
    }
    let mut contents = token.as_bytes().to_vec();
    if !contents.ends_with(b"\n") {
        contents.push(b'\n');
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fsx::atomic_write_with_permissions(
            &path,
            &contents,
            std::fs::Permissions::from_mode(0o600),
        )?;
    }
    #[cfg(not(unix))]
    {
        fsx::atomic_write(&path, &contents)?;
    }
    Ok(())
}

fn remove_token_file(home: &Home) -> anyhow::Result<()> {
    let path = home.tunnel_token_file();
    match fsx::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn remove_container(home: &Home, env: &Env) -> anyhow::Result<()> {
    let name = container_name(home);
    let bin = docker_bin(env);
    let result = Invocation::program(&bin, &["rm", "-f", &name]).run(DOCKER_CMD_TIMEOUT)?;
    if !result.success {
        let stderr_lower = result.stderr.to_ascii_lowercase();
        if !(stderr_lower.contains("no such container") || stderr_lower.contains("no such object"))
        {
            anyhow::bail!("`{bin} rm -f {name}` failed");
        }
    }
    Ok(())
}

fn start_existing_container(home: &Home, env: &Env) -> anyhow::Result<()> {
    let name = container_name(home);
    let bin = docker_bin(env);
    let result = Invocation::program(&bin, &["start", &name]).run(DOCKER_CMD_TIMEOUT)?;
    if !result.success {
        anyhow::bail!("`{bin} start {name}` failed");
    }
    Ok(())
}

fn run_container(
    home: &Home,
    env: &Env,
    cfg: &TunnelConfig,
    token_hash: &str,
) -> anyhow::Result<()> {
    let name = container_name(home);
    let bin = docker_bin(env);
    let token_path = home.tunnel_token_file();
    let user_arg = {
        #[cfg(unix)]
        {
            format!(
                "{}:{}",
                rustix::process::getuid().as_raw(),
                rustix::process::getgid().as_raw()
            )
        }
        #[cfg(not(unix))]
        {
            "65532:65532".to_owned()
        }
    };
    let mount_arg = format!(
        "type=bind,source={},target={CONTAINER_TOKEN_MOUNT_PATH},readonly",
        token_path.display()
    );
    let home_label = format!("{LABEL_HOME}={}", home.root().display());
    let image_label = format!("{LABEL_IMAGE}={}", cfg.image);
    let metrics_label = format!("{LABEL_METRICS_PORT}={}", cfg.metrics_port);
    let hash_label = format!("{LABEL_TOKEN_SHA256}={token_hash}");
    let metrics_bind = format!("127.0.0.1:{}", cfg.metrics_port);

    let args = [
        "run",
        "-d",
        "--name",
        name.as_str(),
        "--restart",
        "unless-stopped",
        "--network",
        "host",
        "--user",
        user_arg.as_str(),
        "--read-only",
        "--cap-drop",
        "ALL",
        "--security-opt",
        "no-new-privileges:true",
        "--label",
        "instrukt.managed=true",
        "--label",
        "instrukt.resource=tunnel",
        "--label",
        home_label.as_str(),
        "--label",
        image_label.as_str(),
        "--label",
        metrics_label.as_str(),
        "--label",
        hash_label.as_str(),
        "--mount",
        mount_arg.as_str(),
        cfg.image.as_str(),
        "tunnel",
        "--no-autoupdate",
        "--metrics",
        metrics_bind.as_str(),
        "run",
        "--token-file",
        CONTAINER_TOKEN_MOUNT_PATH,
    ];

    let result = Invocation::program(&bin, &args).run(DOCKER_CMD_TIMEOUT)?;
    if !result.success {
        anyhow::bail!(
            "`{bin} run` for tunnel container `{name}` failed; check Docker daemon access and image availability"
        );
    }
    Ok(())
}

/// Probes `GET http://127.0.0.1:<metrics_port>/ready` directly without proxies
/// or redirects. Returns `Ok(true)` on HTTP 200, `Ok(false)` on non-200, or
/// `Err(detail)` on transport failure.
pub(crate) fn probe_readiness(metrics_port: u16) -> Result<bool, String> {
    let client = build_direct_single_send_client(&ClientConfig {
        connect_timeout: READY_CONNECT_TIMEOUT,
        request_timeout: READY_REQUEST_TIMEOUT,
        user_agent: "instrukt".to_owned(),
        follow_redirects: false,
    })
    .map_err(|_| "failed to construct loopback readiness probe client".to_owned())?;
    let url = format!("http://127.0.0.1:{metrics_port}/ready");
    instrukt_outside::runtime::block_on(async move {
        let response = client.get(&url).send().await.map_err(|_| {
            format!("loopback readiness endpoint 127.0.0.1:{metrics_port}/ready unreachable")
        })?;
        let status = response.status().as_u16();
        let _ = read_bounded_body(response, MAX_READY_BODY_BYTES).await;
        Ok(status == 200)
    })
    .map_err(|error| format!("async runtime unavailable: {error}"))?
}

fn withdraw(request: &Request<'_>, complete: bool, report: &mut Report) {
    let token_path = request.home.tunnel_token_file();
    let has_token_file = token_path.symlink_metadata().is_ok();
    let has_override = request
        .env
        .get(DOCKER_BIN_ENV)
        .is_some_and(|v| !v.trim().is_empty());
    if !has_token_file && !has_override {
        return;
    }
    let name = container_name(request.home);
    match inspect_container(request.home, request.env) {
        ContainerInspection::Missing => {
            if has_token_file {
                if request.check {
                    report.finding(
                        ResourceKind::Tunnel,
                        format!(
                            "obsolete tunnel token file {} remains while `ingress.tunnel` is not active; run `instrukt install`",
                            token_path.display()
                        ),
                    );
                    report.resource(
                        ResourceKind::Tunnel,
                        Disposition::Unmet,
                        vec![token_path],
                        &[],
                        "obsolete tunnel token file awaits withdrawal",
                    );
                } else if complete {
                    if let Err(error) = remove_token_file(request.home) {
                        report.finding(ResourceKind::Tunnel, error);
                    } else {
                        report.resource(
                            ResourceKind::Tunnel,
                            Disposition::Withdrawn,
                            vec![token_path],
                            &[],
                            "removed obsolete tunnel token file",
                        );
                    }
                }
            }
        }
        ContainerInspection::Owned { .. } => {
            if request.check {
                report.finding(
                    ResourceKind::Tunnel,
                    format!(
                        "tunnel container `{name}` is present while `ingress.tunnel` is not active on this computer; run `instrukt install` to withdraw it"
                    ),
                );
                report.resource(
                    ResourceKind::Tunnel,
                    Disposition::Unmet,
                    vec![token_path],
                    &[],
                    format!("obsolete tunnel container `{name}` awaits withdrawal"),
                );
            } else if complete {
                if let Err(error) = remove_container(request.home, request.env) {
                    report.finding(ResourceKind::Tunnel, error);
                    report.resource(
                        ResourceKind::Tunnel,
                        Disposition::Unmet,
                        vec![token_path],
                        &[],
                        format!("failed to withdraw tunnel container `{name}`"),
                    );
                } else if let Err(error) = remove_token_file(request.home) {
                    report.finding(ResourceKind::Tunnel, error);
                } else {
                    report.resource(
                        ResourceKind::Tunnel,
                        Disposition::Withdrawn,
                        vec![token_path],
                        &[],
                        format!("withdrew tunnel container `{name}` and token file"),
                    );
                }
            }
        }
        ContainerInspection::Foreign => {
            if has_token_file {
                report.finding(
                    ResourceKind::Tunnel,
                    format!(
                        "container `{name}` is not labeled as owned by this instrukt home; refusing to withdraw it"
                    ),
                );
            }
        }
        ContainerInspection::Unavailable(detail) => {
            if has_token_file {
                report.finding(ResourceKind::Tunnel, detail);
            }
        }
    }
}

/// Converges or checks the guest's outbound Cloudflare Tunnel container during
/// `instrukt install` (events / all scopes).
pub(super) fn converge(request: &Request<'_>, complete: bool, report: &mut Report) {
    let token_path = request.home.tunnel_token_file();
    match inspect_global_tunnel(request.home) {
        Ok(TunnelAdmission::Unconfigured) => {
            withdraw(request, complete, report);
        }
        Ok(TunnelAdmission::Withheld(findings)) => {
            for finding in &findings {
                report.finding(
                    ResourceKind::Tunnel,
                    format!(
                        "`{}`: {}; outbound tunnel is withheld without withdrawing any existing container",
                        finding.key, finding.message
                    ),
                );
            }
            report.resource(
                ResourceKind::Tunnel,
                Disposition::Unmet,
                vec![token_path],
                &[],
                "outbound tunnel configuration is withheld; fix findings in ~/.instrukt/instrukt.yaml and rerun `instrukt install`",
            );
        }
        Ok(TunnelAdmission::Admitted(cfg)) => {
            let machine = match existing_machine_id(request.home) {
                Ok(Some(id)) => id,
                Ok(None) => {
                    let cause = "machine identity missing; restore state/machine-id before converging outbound tunnel";
                    report.finding(ResourceKind::Tunnel, cause);
                    report.resource(
                        ResourceKind::Tunnel,
                        Disposition::Unmet,
                        vec![token_path],
                        &[],
                        cause,
                    );
                    return;
                }
                Err(error) => {
                    let cause = error.to_string();
                    report.finding(ResourceKind::Tunnel, &cause);
                    report.resource(
                        ResourceKind::Tunnel,
                        Disposition::Unmet,
                        vec![token_path],
                        &[],
                        cause,
                    );
                    return;
                }
            };
            if machine != cfg.computer {
                withdraw(request, complete, report);
                return;
            }
            if !platform_supported(request.env) {
                let cause = "outbound tunnel containers are supported on Linux ingress guests (no macOS launchd equivalent)";
                report.finding(ResourceKind::Tunnel, cause);
                report.resource(
                    ResourceKind::Tunnel,
                    Disposition::Unmet,
                    vec![token_path],
                    &[],
                    cause,
                );
                return;
            }
            converge_admitted(request, &cfg, report);
        }
        Err(error) => {
            let cause = error.to_string();
            report.finding(ResourceKind::Tunnel, &cause);
            report.resource(
                ResourceKind::Tunnel,
                Disposition::Unmet,
                vec![token_path],
                &[],
                cause,
            );
        }
    }
}

fn converge_admitted(request: &Request<'_>, cfg: &TunnelConfig, report: &mut Report) {
    let name = container_name(request.home);
    let token_path = request.home.tunnel_token_file();
    let expected_hash = token_sha256_hex(cfg.token.expose());
    let expected_port = cfg.metrics_port.to_string();
    let projects = vec![format!("ingress:{}", cfg.url)];

    match inspect_container(request.home, request.env) {
        ContainerInspection::Unavailable(detail) => {
            report.finding(ResourceKind::Tunnel, &detail);
            report.resource(
                ResourceKind::Tunnel,
                Disposition::Unmet,
                vec![token_path],
                &projects,
                detail,
            );
        }
        ContainerInspection::Foreign => {
            let cause = format!(
                "container `{name}` already exists without instrukt home ownership labels; refusing to overwrite it"
            );
            report.finding(ResourceKind::Tunnel, &cause);
            report.resource(
                ResourceKind::Tunnel,
                Disposition::Unmet,
                vec![token_path],
                &projects,
                cause,
            );
        }
        ContainerInspection::Missing => {
            if request.check {
                let cause = format!(
                    "outbound tunnel container `{name}` is missing for {}; run `instrukt install`",
                    cfg.url
                );
                report.finding(ResourceKind::Tunnel, &cause);
                report.resource(
                    ResourceKind::Tunnel,
                    Disposition::Unmet,
                    vec![token_path],
                    &projects,
                    cause,
                );
                return;
            }
            if let Err(error) = write_token_file(request.home, cfg.token.expose())
                .and_then(|()| run_container(request.home, request.env, cfg, &expected_hash))
            {
                let cause = error.to_string();
                report.finding(ResourceKind::Tunnel, &cause);
                report.resource(
                    ResourceKind::Tunnel,
                    Disposition::Unmet,
                    vec![token_path],
                    &projects,
                    cause,
                );
                return;
            }
            report.resource(
                ResourceKind::Tunnel,
                Disposition::Installed,
                vec![token_path],
                &projects,
                format!("started `{name}` ({}) for {}", cfg.image, cfg.url),
            );
        }
        ContainerInspection::Owned {
            running,
            image,
            metrics_port,
            token_sha256,
        } => {
            let labels_match = image.as_deref() == Some(cfg.image.as_str())
                && metrics_port.as_deref() == Some(expected_port.as_str())
                && token_sha256.as_deref() == Some(expected_hash.as_str());
            let file_ok = token_file_matches(&token_path, &expected_hash);

            if !labels_match || !file_ok {
                if request.check {
                    let cause = format!(
                        "outbound tunnel container `{name}` or token file drifted from configured image/metrics/token; run `instrukt install` to recreate it"
                    );
                    report.finding(ResourceKind::Tunnel, &cause);
                    report.resource(
                        ResourceKind::Tunnel,
                        Disposition::Unmet,
                        vec![token_path],
                        &projects,
                        cause,
                    );
                    return;
                }
                if let Err(error) = write_token_file(request.home, cfg.token.expose())
                    .and_then(|()| remove_container(request.home, request.env))
                    .and_then(|()| run_container(request.home, request.env, cfg, &expected_hash))
                {
                    let cause = error.to_string();
                    report.finding(ResourceKind::Tunnel, &cause);
                    report.resource(
                        ResourceKind::Tunnel,
                        Disposition::Unmet,
                        vec![token_path],
                        &projects,
                        cause,
                    );
                    return;
                }
                report.resource(
                    ResourceKind::Tunnel,
                    Disposition::Repaired,
                    vec![token_path],
                    &projects,
                    format!("recreated `{name}` ({}) for {}", cfg.image, cfg.url),
                );
                return;
            }

            if !running {
                if request.check {
                    let cause = format!(
                        "outbound tunnel container `{name}` is stopped for {}; run `instrukt install` to start it",
                        cfg.url
                    );
                    report.finding(ResourceKind::Tunnel, &cause);
                    report.resource(
                        ResourceKind::Tunnel,
                        Disposition::Unmet,
                        vec![token_path],
                        &projects,
                        cause,
                    );
                    return;
                }
                if let Err(error) = start_existing_container(request.home, request.env) {
                    let cause = error.to_string();
                    report.finding(ResourceKind::Tunnel, &cause);
                    report.resource(
                        ResourceKind::Tunnel,
                        Disposition::Unmet,
                        vec![token_path],
                        &projects,
                        cause,
                    );
                    return;
                }
                report.resource(
                    ResourceKind::Tunnel,
                    Disposition::Repaired,
                    vec![token_path],
                    &projects,
                    format!("restarted `{name}` for {}", cfg.url),
                );
                return;
            }

            if request.check {
                match probe_readiness(cfg.metrics_port) {
                    Ok(true) => {
                        report.resource(
                            ResourceKind::Tunnel,
                            Disposition::Reused,
                            vec![token_path],
                            &projects,
                            format!(
                                "`{name}` running and connected to Cloudflare edge for {}",
                                cfg.url
                            ),
                        );
                    }
                    Ok(false) => {
                        let cause = format!(
                            "outbound tunnel container `{name}` is running but not ready on 127.0.0.1:{}/ready (no active Cloudflare edge connection); check guest outbound HTTPS access, tunnel token validity, and `docker logs {name}`",
                            cfg.metrics_port
                        );
                        report.finding(ResourceKind::Tunnel, &cause);
                        report.resource(
                            ResourceKind::Tunnel,
                            Disposition::Unmet,
                            vec![token_path],
                            &projects,
                            cause,
                        );
                    }
                    Err(detail) => {
                        let cause = format!(
                            "outbound tunnel container `{name}` is running but readiness probe failed ({detail}); inspect `docker logs {name}` and rerun `instrukt install`"
                        );
                        report.finding(ResourceKind::Tunnel, &cause);
                        report.resource(
                            ResourceKind::Tunnel,
                            Disposition::Unmet,
                            vec![token_path],
                            &projects,
                            cause,
                        );
                    }
                }
            } else {
                report.resource(
                    ResourceKind::Tunnel,
                    Disposition::Reused,
                    vec![token_path],
                    &projects,
                    format!("`{name}` running ({}) for {}", cfg.image, cfg.url),
                );
            }
        }
    }
}

/// Secret-free diagnostic status of `ingress.tunnel` for `instrukt events status`.
/// Returns `null` when `ingress.tunnel` is not configured.
pub(super) fn events_status_json(home: &Home, env: &Env) -> serde_json::Value {
    match inspect_global_tunnel(home) {
        Ok(TunnelAdmission::Unconfigured) => serde_json::Value::Null,
        Ok(TunnelAdmission::Withheld(findings)) => serde_json::json!({
            "state": "withheld",
            "findings": findings.iter().map(|f| serde_json::json!({
                "key": f.key,
                "message": f.message,
            })).collect::<Vec<_>>(),
        }),
        Ok(TunnelAdmission::Admitted(cfg)) => {
            let computer = existing_machine_id(home).ok().flatten();
            let designated = computer.as_ref() == Some(&cfg.computer);
            let name = container_name(home);
            if !designated {
                return serde_json::json!({
                    "state": "not_designated",
                    "url": cfg.url,
                    "designated_computer": cfg.computer.as_str(),
                    "computer": computer.as_ref().map(|c| c.as_str()),
                });
            }
            if !platform_supported(env) {
                return serde_json::json!({
                    "state": "unsupported_platform",
                    "url": cfg.url,
                    "container": name,
                    "image": cfg.image,
                    "metrics_port": cfg.metrics_port,
                    "container_running": false,
                    "ready": false,
                    "detail": "outbound tunnel containers run on Linux ingress guests",
                });
            }
            match inspect_container(home, env) {
                ContainerInspection::Owned { running: true, .. } => {
                    match probe_readiness(cfg.metrics_port) {
                        Ok(true) => serde_json::json!({
                            "state": "ready",
                            "url": cfg.url,
                            "container": name,
                            "image": cfg.image,
                            "metrics_port": cfg.metrics_port,
                            "container_running": true,
                            "ready": true,
                            "detail": "tunnel connected to Cloudflare edge",
                        }),
                        Ok(false) => serde_json::json!({
                            "state": "unhealthy",
                            "url": cfg.url,
                            "container": name,
                            "image": cfg.image,
                            "metrics_port": cfg.metrics_port,
                            "container_running": true,
                            "ready": false,
                            "detail": format!("no active Cloudflare edge connection on 127.0.0.1:{}/ready; check outbound HTTPS access and `docker logs {name}`", cfg.metrics_port),
                        }),
                        Err(detail) => serde_json::json!({
                            "state": "unhealthy",
                            "url": cfg.url,
                            "container": name,
                            "image": cfg.image,
                            "metrics_port": cfg.metrics_port,
                            "container_running": true,
                            "ready": false,
                            "detail": format!("{detail}; inspect `docker logs {name}`"),
                        }),
                    }
                }
                ContainerInspection::Owned { running: false, .. } => serde_json::json!({
                    "state": "stopped",
                    "url": cfg.url,
                    "container": name,
                    "image": cfg.image,
                    "metrics_port": cfg.metrics_port,
                    "container_running": false,
                    "ready": false,
                    "detail": format!("tunnel container `{name}` is stopped; run `instrukt install` to start it"),
                }),
                ContainerInspection::Missing => serde_json::json!({
                    "state": "missing",
                    "url": cfg.url,
                    "container": name,
                    "image": cfg.image,
                    "metrics_port": cfg.metrics_port,
                    "container_running": false,
                    "ready": false,
                    "detail": format!("tunnel container `{name}` is not installed; run `instrukt install`"),
                }),
                ContainerInspection::Foreign => serde_json::json!({
                    "state": "conflict",
                    "url": cfg.url,
                    "container": name,
                    "container_running": false,
                    "ready": false,
                    "detail": format!("container `{name}` is not owned by this instrukt home"),
                }),
                ContainerInspection::Unavailable(detail) => serde_json::json!({
                    "state": "unavailable",
                    "url": cfg.url,
                    "container": name,
                    "container_running": false,
                    "ready": false,
                    "detail": detail,
                }),
            }
        }
        Err(error) => serde_json::json!({
            "state": "error",
            "detail": error.to_string(),
        }),
    }
}
