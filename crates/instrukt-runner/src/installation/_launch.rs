//! The receiver's invocation, written by every install and validated by the
//! receiver where it reads it, separate from native socket custody.
use crate::{install::Scheduler, process::Invocation};
use instrukt_core::home::Home;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::PathBuf};
use std::{
    io::{Read, Write},
    time::Duration,
};
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReceiverLaunch {
    schema_version: u32,
    pub executable: PathBuf,
    pub environment: BTreeMap<String, String>,
    port: u16,
}
impl ReceiverLaunch {
    pub fn file(home: &Home, port: u16) -> PathBuf {
        home.state_dir()
            .join("receiver")
            .join(format!("{port}.json"))
    }
    pub fn desired(request: &super::Request<'_>, port: u16) -> Self {
        Self {
            schema_version: 1,
            executable: request.wake.executable.into(),
            port,
            environment: request.wake.environment(),
        }
    }
    pub fn encode(&self) -> anyhow::Result<String> {
        Ok(serde_json::to_string_pretty(self)?)
    }
    pub fn parse(bytes: &[u8], port: u16) -> anyhow::Result<Self> {
        let value: Self = serde_json::from_slice(bytes)?;
        anyhow::ensure!(
            value.schema_version == 1 && value.port == port && value.executable.is_absolute(),
            "invalid owned receiver invocation; rerun instrukt install"
        );
        anyhow::ensure!(
            value.environment.keys().all(|key| matches!(
                key.as_str(),
                "HOME" | "INSTRUKT_HOME" | "INSTRUKT_DEVELOPMENT" | "PATH"
            ) || crate::install::LOCATION_VARIABLES
                .contains(&key.as_str())),
            "invalid receiver environment shape"
        );
        Ok(value)
    }
    pub fn applied(&self, digest: &str) -> bool {
        std::env::var("INSTRUKT_RECEIVER_APPLIED").ok().as_deref() == Some(digest)
            && std::env::current_exe().ok().as_deref() == Some(self.executable.as_path())
            && self
                .environment
                .iter()
                .all(|(key, value)| std::env::var(key).ok().as_ref() == Some(value))
    }
}
pub(crate) fn owned(home: &Home, port: u16) -> anyhow::Result<Option<(ReceiverLaunch, String)>> {
    let file = ReceiverLaunch::file(home, port);
    let Some(contents) = super::_services::receiver_file(&file)? else {
        return Ok(None);
    };
    let digest = hex::encode(Sha256::digest(contents.as_bytes()));
    Ok(Some((
        ReceiverLaunch::parse(contents.as_bytes(), port)?,
        digest,
    )))
}

#[derive(Serialize, Deserialize)]
struct Execution {
    pid: u32,
    invocation: String,
}

pub(crate) const PROBE_PATH: &str = "/_instrukt/receiver";

/// Fingerprint only this running process and its machine-local invocation settings.
pub(crate) fn running(port: u16) -> anyhow::Result<String> {
    let mut environment = ["HOME", "INSTRUKT_HOME", "INSTRUKT_DEVELOPMENT", "PATH"]
        .into_iter()
        .map(|key| Ok((key.into(), std::env::var(key)?)))
        .collect::<Result<BTreeMap<String, String>, std::env::VarError>>()?;
    environment.extend(
        crate::install::LOCATION_VARIABLES
            .iter()
            .filter_map(|key| std::env::var(key).ok().map(|v| ((*key).to_owned(), v))),
    );
    let invocation = ReceiverLaunch {
        schema_version: 1,
        executable: std::env::current_exe()?,
        environment,
        port,
    };
    Ok(serde_json::to_string(&Execution {
        pid: std::process::id(),
        invocation: hex::encode(Sha256::digest(invocation.encode()?.as_bytes())),
    })?)
}

/// A dedicated machine-local probe never evaluates project webhook declarations.
pub(crate) fn verify(
    home: &Home,
    scheduler: Scheduler,
    unit: &str,
    port: u16,
) -> anyhow::Result<()> {
    let (_, desired) = owned(home, port)?.ok_or_else(|| {
        anyhow::anyhow!("receiver execution has no invocation; run instrukt install")
    })?;
    let pid = live_process(scheduler, unit)?;
    let timeout = Duration::from_secs(3);
    let mut stream = std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        timeout,
    )?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    stream.write_all(
        format!("GET {PROBE_PATH} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .as_bytes(),
    )?;
    let mut response = String::new();
    stream.take(4096).read_to_string(&mut response)?;
    let (headers, body) = response.split_once("\r\n\r\n").ok_or_else(|| {
        anyhow::anyhow!("receiver execution proof is missing; run instrukt install")
    })?;
    anyhow::ensure!(
        headers
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            == Some("200"),
        "running receiver does not prove the desired executable/environment; run instrukt install"
    );
    let observed: Execution = serde_json::from_str(body)?;
    anyhow::ensure!(
        observed.pid == pid && observed.invocation == desired,
        "running receiver does not prove the desired executable/environment; run instrukt install"
    );
    Ok(())
}

/// launchctl's documented override affects one invocation; the receiver arms the next
/// start before serving so a cached pre-invocation launcher cannot return on restart.
pub(crate) fn arm(home: &Home, port: u16) -> anyhow::Result<()> {
    let locations = crate::install::SchedulerLocations::resolve(
        home,
        &instrukt_core::config::Env::from_process(),
    )?;
    let Some(unit) = super::_services::launchd_receiver(home, &locations, port) else {
        return Ok(());
    };
    let (desired, _) =
        owned(home, port)?.ok_or_else(|| anyhow::anyhow!("missing owned receiver invocation"))?;
    let uid = Invocation::program("id", &["-u"]).run(Duration::from_secs(10))?;
    anyhow::ensure!(uid.success, "cannot identify the launchd user domain");
    let uid = uid.stdout.trim().parse::<u32>()?;
    let executable = desired.executable.display().to_string();
    let mut args = vec![
        "debug".to_owned(),
        format!("gui/{uid}/{unit}"),
        "--program".into(),
        executable.clone(),
        "--environment".into(),
    ];
    args.extend(
        desired
            .environment
            .iter()
            .map(|(key, value)| format!("{key}={value}")),
    );
    args.extend([
        "--".into(),
        executable,
        "webhooks".into(),
        "serve".into(),
        "--socket-activation".into(),
    ]);
    let refs = args.iter().map(String::as_str).collect::<Vec<_>>();
    let result = Invocation::program("launchctl", &refs).run(Duration::from_secs(30))?;
    anyhow::ensure!(
        result.success,
        "launchd cannot apply the desired receiver invocation; restore launchctl debug access and rerun instrukt install"
    );
    Ok(())
}

// Check manager process state before connecting: a read must not activate a cold service.
fn live_process(scheduler: Scheduler, unit: &str) -> anyhow::Result<u32> {
    let pid = match scheduler {
        Scheduler::Launchd => {
            let result =
                Invocation::program("launchctl", &["list"]).run(Duration::from_secs(10))?;
            anyhow::ensure!(result.success, "cannot inspect launchd receiver process");
            result.stdout.lines().find_map(|line| {
                let mut fields = line.split_whitespace();
                let pid = fields.next()?;
                fields.next()?;
                (fields.next()? == unit)
                    .then(|| pid.parse::<u32>().ok())
                    .flatten()
            })
        }
        Scheduler::SystemdUser => {
            let service = format!("{}.service", unit.trim_end_matches(".socket"));
            let result = Invocation::program(
                "systemctl",
                &["--user", "show", &service, "--property=MainPID", "--value"],
            )
            .run(Duration::from_secs(10))?;
            anyhow::ensure!(result.success, "cannot inspect systemd receiver process");
            result.stdout.trim().parse::<u32>().ok()
        }
        Scheduler::Crontab => None,
    };
    pid.filter(|pid| *pid != 0)
        .ok_or_else(|| anyhow::anyhow!("receiver process is not running; run instrukt install"))
}

/// Which receiver route installation probes to verify live HTTP health without
/// publishing an event or issuing a sign-in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ReceiverProbe {
    /// A declared signed webhook route (`/hooks/inbound/<kind>/<slug>/<domain>`):
    /// an unsigned `POST` must be rejected with `401`.
    SignedWebhook { route: String },
    /// The reserved sign-in return route on a sign-in-only ingress with no
    /// declared webhook source: `PUT` must receive the sign-in handler's own
    /// `405` refusal ([`crate::webhooks::SIGN_IN_METHOD_NOT_ALLOWED_BODY`]) and
    /// privacy headers (`no-store`, `no-referrer`).
    SignInReturn,
    /// The reserved product feedback intake route on a feedback-only ingress:
    /// `PUT` must receive the feedback handler's own `405` refusal
    /// ([`crate::feedback::FEEDBACK_METHOD_NOT_ALLOWED_BODY`]).
    Feedback,
}

impl ReceiverProbe {
    fn route(&self) -> std::borrow::Cow<'_, str> {
        match self {
            Self::SignedWebhook { route } => std::borrow::Cow::Borrowed(route),
            Self::SignInReturn => std::borrow::Cow::Owned(format!(
                "{}00000000000000000000000000000000",
                crate::webhooks::SIGN_IN_RETURN_PREFIX
            )),
            Self::Feedback => std::borrow::Cow::Borrowed(crate::feedback::FEEDBACK_HTTP_PATH),
        }
    }
}

const RECEIVER_HEALTH_BODY_LIMIT: usize = 4096;

pub(super) fn receiver_health(port: u16, probe: &ReceiverProbe) -> anyhow::Result<()> {
    let timeout = Duration::from_secs(3);
    let url = format!("http://127.0.0.1:{port}{}", probe.route());
    let (status, headers, body) = instrukt_outside::runtime::block_on(async {
        let client = instrukt_outside::http::build_client(&instrukt_outside::http::ClientConfig {
            connect_timeout: timeout,
            request_timeout: timeout,
            follow_redirects: false,
            ..Default::default()
        })?;
        // Rejection exercises the real receiver without publishing an event or
        // issuing a sign-in.
        let request = match probe {
            ReceiverProbe::SignedWebhook { .. } => client.post(&url),
            ReceiverProbe::SignInReturn | ReceiverProbe::Feedback => client.put(&url),
        };
        let response = request.send().await.map_err(|error| {
            if error.is_connect() {
                anyhow::anyhow!(
                    "receiver loopback socket is unavailable; inspect the owned service and rerun instrukt install"
                )
            } else {
                anyhow::anyhow!(
                    "receiver health timed out or failed; inspect the owned receiver and rerun instrukt install"
                )
            }
        })?;
        let status = response.status();
        let headers = response.headers().clone();
        let body = instrukt_outside::http::read_bounded_body(response, RECEIVER_HEALTH_BODY_LIMIT)
            .await
            .map_err(|_| {
                anyhow::anyhow!(
                    "receiver health timed out or failed; inspect the owned receiver and rerun instrukt install"
                )
            })?;
        anyhow::Ok((status, headers, body))
    })??;
    validate_receiver_health_response(probe, status, &headers, &body)
}

fn validate_receiver_health_response(
    probe: &ReceiverProbe,
    status: reqwest::StatusCode,
    headers: &reqwest::header::HeaderMap,
    body: &[u8],
) -> anyhow::Result<()> {
    match probe {
        ReceiverProbe::SignedWebhook { .. } => {
            anyhow::ensure!(
                status == reqwest::StatusCode::UNAUTHORIZED,
                "receiver health did not reject an unsigned request; inspect placement, source secrets and the owned service before rerunning instrukt install"
            );
        }
        ReceiverProbe::SignInReturn => {
            let matched = status == reqwest::StatusCode::METHOD_NOT_ALLOWED
                && body == crate::webhooks::SIGN_IN_METHOD_NOT_ALLOWED_BODY.as_bytes()
                && has_header(
                    headers,
                    reqwest::header::CACHE_CONTROL,
                    crate::webhooks::SIGN_IN_CACHE_CONTROL,
                )
                && has_header(
                    headers,
                    reqwest::header::REFERRER_POLICY,
                    crate::webhooks::SIGN_IN_REFERRER_POLICY,
                );
            anyhow::ensure!(
                matched,
                "receiver health did not receive the sign-in handler's 405 refusal; inspect placement, ingress.url and the owned service before rerunning instrukt install"
            );
        }
        ReceiverProbe::Feedback => {
            let matched = status == reqwest::StatusCode::METHOD_NOT_ALLOWED
                && body == crate::feedback::FEEDBACK_METHOD_NOT_ALLOWED_BODY.as_bytes();
            anyhow::ensure!(
                matched,
                "receiver health did not receive the feedback handler's 405 refusal; inspect placement, feedback.receiver and the owned service before rerunning instrukt install"
            );
        }
    }
    Ok(())
}

fn has_header(
    headers: &reqwest::header::HeaderMap,
    name: reqwest::header::HeaderName,
    expected: &str,
) -> bool {
    headers
        .get_all(name)
        .iter()
        .any(|value| value.to_str().ok().map(str::trim) == Some(expected))
}

#[cfg(test)]
mod tests {
    use super::{ReceiverProbe, validate_receiver_health_response};
    use crate::webhooks::{
        SIGN_IN_CACHE_CONTROL, SIGN_IN_METHOD_NOT_ALLOWED_BODY, SIGN_IN_REFERRER_POLICY,
    };
    use reqwest::StatusCode;
    use reqwest::header::{CACHE_CONTROL, HeaderMap, HeaderValue, REFERRER_POLICY};

    fn sign_in_privacy_headers() -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            CACHE_CONTROL,
            HeaderValue::from_static(SIGN_IN_CACHE_CONTROL),
        );
        headers.insert(
            REFERRER_POLICY,
            HeaderValue::from_static(SIGN_IN_REFERRER_POLICY),
        );
        headers
    }

    #[test]
    fn sign_in_probe_accepts_sign_in_handlers_405_refusal_with_privacy_headers() {
        let result = validate_receiver_health_response(
            &ReceiverProbe::SignInReturn,
            StatusCode::METHOD_NOT_ALLOWED,
            &sign_in_privacy_headers(),
            SIGN_IN_METHOD_NOT_ALLOWED_BODY.as_bytes(),
        );
        assert!(result.is_ok());
    }

    #[test]
    fn sign_in_probe_rejects_foreign_405_without_sign_in_handler_body() {
        let result = validate_receiver_health_response(
            &ReceiverProbe::SignInReturn,
            StatusCode::METHOD_NOT_ALLOWED,
            &sign_in_privacy_headers(),
            b"<html>405 Not Allowed</html>",
        );
        assert!(result.is_err());
    }

    #[test]
    fn sign_in_probe_rejects_405_missing_cache_control_no_store() {
        let mut headers = HeaderMap::new();
        headers.insert(
            REFERRER_POLICY,
            HeaderValue::from_static(SIGN_IN_REFERRER_POLICY),
        );
        let result = validate_receiver_health_response(
            &ReceiverProbe::SignInReturn,
            StatusCode::METHOD_NOT_ALLOWED,
            &headers,
            SIGN_IN_METHOD_NOT_ALLOWED_BODY.as_bytes(),
        );
        assert!(result.is_err());
    }

    #[test]
    fn sign_in_probe_rejects_405_missing_referrer_policy_no_referrer() {
        let mut headers = HeaderMap::new();
        headers.insert(
            CACHE_CONTROL,
            HeaderValue::from_static(SIGN_IN_CACHE_CONTROL),
        );
        let result = validate_receiver_health_response(
            &ReceiverProbe::SignInReturn,
            StatusCode::METHOD_NOT_ALLOWED,
            &headers,
            SIGN_IN_METHOD_NOT_ALLOWED_BODY.as_bytes(),
        );
        assert!(result.is_err());
    }

    #[test]
    fn sign_in_probe_rejects_non_405_status() {
        let result = validate_receiver_health_response(
            &ReceiverProbe::SignInReturn,
            StatusCode::UNAUTHORIZED,
            &sign_in_privacy_headers(),
            SIGN_IN_METHOD_NOT_ALLOWED_BODY.as_bytes(),
        );
        assert!(result.is_err());
    }

    #[test]
    fn signed_webhook_probe_accepts_401() {
        let probe = ReceiverProbe::SignedWebhook {
            route: "/hooks/inbound/project/demo/github".into(),
        };
        assert!(
            validate_receiver_health_response(
                &probe,
                StatusCode::UNAUTHORIZED,
                &HeaderMap::new(),
                b"",
            )
            .is_ok()
        );
    }

    #[test]
    fn signed_webhook_probe_rejects_sign_in_405_refusal() {
        let probe = ReceiverProbe::SignedWebhook {
            route: "/hooks/inbound/project/demo/github".into(),
        };
        assert!(
            validate_receiver_health_response(
                &probe,
                StatusCode::METHOD_NOT_ALLOWED,
                &sign_in_privacy_headers(),
                SIGN_IN_METHOD_NOT_ALLOWED_BODY.as_bytes(),
            )
            .is_err()
        );
    }
}
