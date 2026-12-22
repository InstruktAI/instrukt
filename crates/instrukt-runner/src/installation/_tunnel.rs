//! Native outbound Cloudflare Tunnel service lifecycle
//! (`project/instrukt/spec/feature/runner/outbound-tunnel-ingress`,
//! `project/instrukt/spec/feature/runner/module-installation`).
//!
//! Supervises the native `cloudflared` binary through `installation/_services`
//! (`systemd --user` on Linux, `launchd` on macOS). The resolved tunnel token
//! is written only to a regenerable `0600` file
//! (`<INSTRUKT_HOME>/state/tunnel.token`) and passed via `--token-file` — never
//! via environment variables or CLI arguments.

use std::path::{Path, PathBuf};
use std::time::Duration;

use instrukt_core::config::{TunnelAdmission, TunnelConfig, inspect_global_tunnel};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::machine::existing_machine_id;
use instrukt_outside::http::{ClientConfig, build_direct_single_send_client, read_bounded_body};
use sha2::{Digest as _, Sha256};

use super::_services::{self, ReconcileAdjustment, UnitState};
use super::{Disposition, Report, Request, ResourceKind};
use crate::install::Scheduler;

const READY_CONNECT_TIMEOUT: Duration = Duration::from_secs(1);
const READY_REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_READY_BODY_BYTES: usize = 4 * 1024;

/// Minimum `cloudflared` version supporting `--token-file` for native service
/// execution.
const MIN_CLOUDFLARED_VERSION: &str = "2025.4.0";

fn token_sha256_hex(token: &str) -> String {
    hex::encode(Sha256::digest(token.trim().as_bytes()))
}

/// Discovers an executable `cloudflared` binary from an absolute directory on
/// `path_env`, refusing relative PATH segments and non-executable files.
fn find_cloudflared(path_env: &str) -> Option<PathBuf> {
    std::env::split_paths(path_env)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("cloudflared"))
        .find(|candidate| is_executable_file(candidate))
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        (meta.permissions().mode() & 0o111) != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Checks regular-file metadata and `0600` permissions BEFORE reading bytes so
/// symlinks or overly permissive files are never trusted as valid token state.
fn token_file_matches(path: &Path, expected_sha256: &str) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.file_type().is_symlink() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if (meta.permissions().mode() & 0o777) != 0o600 {
            return false;
        }
    }
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    let trimmed = String::from_utf8_lossy(&bytes);
    token_sha256_hex(trimmed.trim()) == expected_sha256
}

fn write_token_file(home: &Home, token: &str) -> anyhow::Result<()> {
    let path = home.tunnel_token_file();
    if let Some(parent) = path.parent() {
        fsx::create_dir_all(parent)?;
    }
    let contents = token.trim().as_bytes();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fsx::atomic_write_with_permissions(
            &path,
            contents,
            std::fs::Permissions::from_mode(0o600),
        )?;
    }
    #[cfg(not(unix))]
    {
        fsx::atomic_write(&path, contents)?;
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

fn service_log_hint(scheduler: Scheduler, unit: &str) -> String {
    match scheduler {
        Scheduler::SystemdUser => format!("`journalctl --user -u {unit}`"),
        Scheduler::Launchd => format!("launchd logs for `{unit}`"),
        Scheduler::Crontab => "service manager logs".to_owned(),
    }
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

/// Whether this home carries an admitted `ingress.tunnel` targeting this
/// computer's recorded machine ID (used by Linux linger prerequisite checks).
pub(super) fn designated_here(home: &Home) -> bool {
    let Ok(TunnelAdmission::Admitted(cfg)) = inspect_global_tunnel(home) else {
        return false;
    };
    existing_machine_id(home)
        .ok()
        .flatten()
        .is_some_and(|machine| machine == cfg.computer)
}

fn status_payload(
    state: &str,
    cfg: &TunnelConfig,
    service: &str,
    scheduler: Scheduler,
    service_running: bool,
    ready: bool,
    detail: impl Into<String>,
) -> serde_json::Value {
    serde_json::json!({
        "state": state,
        "url": cfg.url,
        "service": service,
        "scheduler": scheduler.name(),
        "metrics_port": cfg.metrics_port,
        "service_running": service_running,
        "ready": ready,
        "detail": detail.into(),
    })
}

fn withdraw(request: &Request<'_>, complete: bool, report: &mut Report) {
    let token_path = request.home.tunnel_token_file();
    let has_token_file = token_path.symlink_metadata().is_ok();
    let has_unit = _services::registered(request, ResourceKind::Tunnel);
    if !has_unit && !has_token_file {
        return;
    }
    if has_unit {
        if let Err(error) =
            _services::withdraw_named(request, ResourceKind::Tunnel, complete, report)
        {
            report.finding(ResourceKind::Tunnel, error);
            return;
        }
        if !request.check && complete && has_token_file {
            if let Err(error) = remove_token_file(request.home) {
                report.finding(ResourceKind::Tunnel, error);
            }
        } else if request.check && has_token_file {
            report.finding(
                ResourceKind::Tunnel,
                format!(
                    "obsolete tunnel token file {} remains while `ingress.tunnel` is not active; run `instrukt install`",
                    token_path.display()
                ),
            );
        }
        return;
    }
    // Orphan token file without any registered service unit.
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

/// Converges or checks the native `cloudflared` service during
/// `instrukt install` (events / all scopes) and populates `report.tunnel_status`
/// for `instrukt events status`.
pub(super) fn converge(request: &Request<'_>, complete: bool, report: &mut Report) {
    let token_path = request.home.tunnel_token_file();
    match inspect_global_tunnel(request.home) {
        Ok(TunnelAdmission::Unconfigured) => {
            report.tunnel_status = None;
            withdraw(request, complete, report);
        }
        Ok(TunnelAdmission::Withheld(findings)) => {
            for finding in &findings {
                report.finding(
                    ResourceKind::Tunnel,
                    format!(
                        "`{}`: {}; outbound tunnel is withheld without withdrawing any existing service",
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
            report.tunnel_status = Some(serde_json::json!({
                "state": "withheld",
                "findings": findings.iter().map(|f| serde_json::json!({
                    "key": f.key,
                    "message": f.message,
                })).collect::<Vec<_>>(),
            }));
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
                    report.tunnel_status = Some(serde_json::json!({
                        "state": "error",
                        "detail": cause,
                    }));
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
                        cause.clone(),
                    );
                    report.tunnel_status = Some(serde_json::json!({
                        "state": "error",
                        "detail": cause,
                    }));
                    return;
                }
            };
            if machine != cfg.computer {
                report.tunnel_status = Some(serde_json::json!({
                    "state": "not_designated",
                    "url": cfg.url,
                    "designated_computer": cfg.computer.as_str(),
                    "computer": machine.as_str(),
                }));
                withdraw(request, complete, report);
                return;
            }
            if request.scheduler == Scheduler::Crontab {
                let cause = "outbound tunnel needs launchd on macOS or systemd user services on Linux; cron cannot keep `cloudflared` running";
                report.finding(ResourceKind::Tunnel, cause);
                report.resource(
                    ResourceKind::Tunnel,
                    Disposition::Unmet,
                    vec![token_path],
                    &[format!("ingress:{}", cfg.url)],
                    cause,
                );
                report.tunnel_status = Some(serde_json::json!({
                    "state": "unsupported_scheduler",
                    "url": cfg.url,
                    "scheduler": request.scheduler.name(),
                    "metrics_port": cfg.metrics_port,
                    "service_running": false,
                    "ready": false,
                    "detail": cause,
                }));
                return;
            }
            converge_admitted(request, &cfg, complete, report);
        }
        Err(error) => {
            let cause = error.to_string();
            report.finding(ResourceKind::Tunnel, &cause);
            report.resource(
                ResourceKind::Tunnel,
                Disposition::Unmet,
                vec![token_path],
                &[],
                cause.clone(),
            );
            report.tunnel_status = Some(serde_json::json!({
                "state": "error",
                "detail": cause,
            }));
        }
    }
}

fn converge_admitted(
    request: &Request<'_>,
    cfg: &TunnelConfig,
    complete: bool,
    report: &mut Report,
) {
    let token_path = request.home.tunnel_token_file();
    let projects = vec![format!("ingress:{}", cfg.url)];
    let identity = _services::tunnel_identity(request);
    let Some(cloudflared) = find_cloudflared(request.wake.path_env) else {
        let cause = format!(
            "`cloudflared` binary not found on PATH; install `cloudflared` ({MIN_CLOUDFLARED_VERSION} or later for `--token-file` support) onto PATH and rerun `instrukt install`"
        );
        report.finding(ResourceKind::Tunnel, &cause);
        report.resource(
            ResourceKind::Tunnel,
            Disposition::Unmet,
            vec![token_path],
            &projects,
            cause.clone(),
        );
        report.tunnel_status = Some(status_payload(
            "unavailable",
            cfg,
            &identity.unit,
            request.scheduler,
            false,
            false,
            cause,
        ));
        return;
    };

    let desired = _services::tunnel(request, &cloudflared, cfg.metrics_port);
    let unit = desired.unit.clone();
    let expected_hash = token_sha256_hex(cfg.token.expose());
    let file_ok = token_file_matches(&token_path, &expected_hash);

    let unit_state = match _services::inspect_unit(request, &desired) {
        Ok(state) => state,
        Err(error) => {
            let detail = error.to_string();
            report.finding(ResourceKind::Tunnel, &detail);
            report.resource(
                ResourceKind::Tunnel,
                Disposition::Unmet,
                vec![token_path],
                &projects,
                detail.clone(),
            );
            report.tunnel_status = Some(status_payload(
                "unavailable",
                cfg,
                &unit,
                request.scheduler,
                false,
                false,
                detail,
            ));
            return;
        }
    };

    match unit_state {
        UnitState::Foreign(other) => {
            let cause = format!(
                "{} runs the instrukt home {other}; refusing to overwrite it",
                unit
            );
            report.finding(ResourceKind::Tunnel, &cause);
            report.resource(
                ResourceKind::Tunnel,
                Disposition::Unmet,
                vec![token_path],
                &projects,
                cause.clone(),
            );
            report.tunnel_status = Some(status_payload(
                "conflict",
                cfg,
                &unit,
                request.scheduler,
                false,
                false,
                cause,
            ));
            return;
        }
        UnitState::UnknownOwner(why) => {
            let cause = format!(
                "{} is left in place: {why}, so whose it is cannot be established",
                unit
            );
            report.finding(ResourceKind::Tunnel, &cause);
            report.resource(
                ResourceKind::Tunnel,
                Disposition::Unmet,
                vec![token_path],
                &projects,
                cause.clone(),
            );
            report.tunnel_status = Some(status_payload(
                "conflict",
                cfg,
                &unit,
                request.scheduler,
                false,
                false,
                cause,
            ));
            return;
        }
        UnitState::Missing | UnitState::Stopped { .. } | UnitState::Running => {}
    }

    if request.check {
        let log_hint = service_log_hint(request.scheduler, &unit);
        let (adjustment, status) = match unit_state {
            UnitState::Missing => (
                ReconcileAdjustment::Normal,
                status_payload(
                    "missing",
                    cfg,
                    &unit,
                    request.scheduler,
                    false,
                    false,
                    format!(
                        "outbound tunnel service `{unit}` is not installed; run `instrukt install`"
                    ),
                ),
            ),
            UnitState::Stopped { manager_active } => {
                let detail = format!(
                    "outbound tunnel service `{unit}` is stopped; run `instrukt install` to start it"
                );
                let adjustment = if manager_active {
                    ReconcileAdjustment::Unmet(detail.clone())
                } else {
                    ReconcileAdjustment::Normal
                };
                (
                    adjustment,
                    status_payload(
                        "stopped",
                        cfg,
                        &unit,
                        request.scheduler,
                        false,
                        false,
                        detail,
                    ),
                )
            }
            UnitState::Running if !file_ok => {
                let detail = format!(
                    "outbound tunnel token file {} is missing or drifted from configured secret; run `instrukt install` to refresh `{unit}`",
                    token_path.display()
                );
                (
                    ReconcileAdjustment::Unmet(detail.clone()),
                    status_payload(
                        "unhealthy",
                        cfg,
                        &unit,
                        request.scheduler,
                        true,
                        false,
                        detail,
                    ),
                )
            }
            UnitState::Running => match probe_readiness(cfg.metrics_port) {
                Ok(true) => (
                    ReconcileAdjustment::Normal,
                    status_payload(
                        "ready",
                        cfg,
                        &unit,
                        request.scheduler,
                        true,
                        true,
                        "tunnel connected to Cloudflare edge",
                    ),
                ),
                Ok(false) => {
                    let detail = format!(
                        "outbound tunnel service `{unit}` is running but not ready on 127.0.0.1:{}/ready (no active Cloudflare edge connection); check guest outbound HTTPS access, tunnel token validity, and {log_hint}",
                        cfg.metrics_port
                    );
                    (
                        ReconcileAdjustment::Unmet(detail.clone()),
                        status_payload(
                            "unhealthy",
                            cfg,
                            &unit,
                            request.scheduler,
                            true,
                            false,
                            detail,
                        ),
                    )
                }
                Err(detail) => {
                    let full = format!(
                        "outbound tunnel service `{unit}` is running but readiness probe failed ({detail}); inspect {log_hint} and rerun `instrukt install`"
                    );
                    (
                        ReconcileAdjustment::Unmet(full.clone()),
                        status_payload(
                            "unhealthy",
                            cfg,
                            &unit,
                            request.scheduler,
                            true,
                            false,
                            full,
                        ),
                    )
                }
            },
            UnitState::Foreign(_) | UnitState::UnknownOwner(_) => unreachable!(),
        };
        if let Err(error) =
            _services::reconcile_with(request, &desired, complete, &projects, adjustment, report)
        {
            let detail = error.to_string();
            report.finding(ResourceKind::Tunnel, &detail);
            report.resource(
                ResourceKind::Tunnel,
                Disposition::Unmet,
                vec![token_path],
                &projects,
                detail.clone(),
            );
            report.tunnel_status = Some(status_payload(
                "unavailable",
                cfg,
                &unit,
                request.scheduler,
                false,
                false,
                detail,
            ));
            return;
        }
        report.tunnel_status = Some(status);
        return;
    }

    // Writing install: stop owned service BEFORE replacing a drifted token file
    // so a failed restart can never leave an old process running beside an
    // already-updated token file.
    if !file_ok
        && let Err(error) = _services::stop_owned(request, &desired)
            .and_then(|()| write_token_file(request.home, cfg.token.expose()))
    {
        let detail = error.to_string();
        report.finding(ResourceKind::Tunnel, &detail);
        report.resource(
            ResourceKind::Tunnel,
            Disposition::Unmet,
            vec![token_path],
            &projects,
            detail,
        );
        return;
    }
    let adjustment = if !file_ok || matches!(unit_state, UnitState::Stopped { .. }) {
        ReconcileAdjustment::RestartRequired
    } else {
        ReconcileAdjustment::Normal
    };
    if let Err(error) =
        _services::reconcile_with(request, &desired, complete, &projects, adjustment, report)
    {
        let detail = error.to_string();
        report.finding(ResourceKind::Tunnel, &detail);
        report.resource(
            ResourceKind::Tunnel,
            Disposition::Unmet,
            vec![token_path],
            &projects,
            detail,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    #[test]
    fn find_cloudflared_requires_absolute_path_and_executable_bit() {
        let dir = tempfile::tempdir().unwrap();
        let non_exec = dir.path().join("nonexec");
        let exec = dir.path().join("exec");
        std::fs::create_dir_all(&non_exec).unwrap();
        std::fs::create_dir_all(&exec).unwrap();

        let non_exec_bin = non_exec.join("cloudflared");
        std::fs::write(&non_exec_bin, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&non_exec_bin, std::fs::Permissions::from_mode(0o644)).unwrap();

        let exec_bin = exec.join("cloudflared");
        std::fs::write(&exec_bin, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&exec_bin, std::fs::Permissions::from_mode(0o755)).unwrap();

        assert_eq!(
            find_cloudflared(&format!("relative:{}", non_exec.display())),
            None
        );
        assert_eq!(
            find_cloudflared(&format!("{}:{}", non_exec.display(), exec.display())),
            Some(exec_bin)
        );
    }

    #[test]
    fn token_file_matches_refuses_symlinks_and_loose_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.token");
        let link = dir.path().join("link.token");
        std::fs::write(&real, "secret-token").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();

        let expected = token_sha256_hex("secret-token");
        assert!(token_file_matches(&real, &expected));
        assert!(!token_file_matches(&link, &expected));

        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!token_file_matches(&real, &expected));
    }
}
