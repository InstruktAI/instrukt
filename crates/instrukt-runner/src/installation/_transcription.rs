//! Local macOS speech-to-text server
//! (`project/instrukt/spec/feature/runner/module-installation`, Local
//! speech-to-text server): while a company home declares a connector on macOS,
//! converges `whisper-server` + `ffmpeg`, the pinned Whisper GGML model under
//! `cache/transcription/`, the owned launchd unit, global `llm.transcription`,
//! and health; withdraws the owned unit when demand ends. Linux and company
//! guests place nothing and write nothing.

use std::io::{Read as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use instrukt_core::BuildIdentity;
use instrukt_core::config::{self, Env, LLM_KEY, LLM_TRANSCRIPTION_KEY, Layer, LlmAdmission};
use serde_yaml_ng::{Mapping, Value};
use sha2::{Digest as _, Sha256};

use super::_demand::Demand;
use super::_services::{self, ReconcileAdjustment};
use super::{_nats, _package, Disposition, InstallScope, Report, Request, ResourceKind};
use crate::install::Scheduler;
use crate::process::Invocation;

/// Outside-call service name recorded when downloading the pinned model.
const MODEL_SERVICE: &str = "huggingface";

/// Pinned Whisper GGML model filename under `cache/transcription/`.
const MODEL_FILE: &str = "ggml-large-v3-turbo-q5_0.bin";

/// Pinned Hugging Face revision, exact byte size, and LFS SHA-256 of the model
/// (`ggerganov/whisper.cpp`, revision `5359861c739e955e79d9a303bcbc70fb988958b1`).
const MODEL_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo-q5_0.bin";
const MODEL_SHA256: &str = "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2";
const MODEL_SIZE: u64 = 574_041_195;

/// Model label written to `llm.transcription.model` (whisper-server ignores it).
const MODEL_LABEL: &str = "whisper-large-v3-turbo";

/// OpenAI-compatible audio transcription route passed to `whisper-server` via
/// `--inference-path` and targeted by the health probe.
pub(super) const INFERENCE_PATH: &str = "/v1/audio/transcriptions";

/// Bounded wait for `brew install whisper-cpp ffmpeg`.
const BREW_INSTALL_TIMEOUT: Duration = Duration::from_secs(600);

/// Bounded wait for streaming the 574 MB model download.
const MODEL_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);

/// Bounded wait for the started/restarted server to load its model and answer.
const START_WAIT: Duration = Duration::from_secs(60);

const PROBE_CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const PROBE_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const PROBE_POLL_INTERVAL: Duration = Duration::from_millis(200);
const MAX_PROBE_BODY_BYTES: usize = 64 * 1024;
const HASH_BUFFER_BYTES: usize = 64 * 1024;

/// Development-build-only loopback model-source override variables
/// (`project/instrukt/policy/deployment-authority`). Ignored by release builds.
const MODEL_URL_ENV: &str = "INSTRUKT_TRANSCRIPTION_MODEL_URL";
const MODEL_SHA256_ENV: &str = "INSTRUKT_TRANSCRIPTION_MODEL_SHA256";
const MODEL_SIZE_ENV: &str = "INSTRUKT_TRANSCRIPTION_MODEL_SIZE";

#[derive(Debug, Clone, PartialEq, Eq)]
struct ModelPin {
    url: String,
    sha256: String,
    size: u64,
}

impl ModelPin {
    fn production() -> Self {
        Self {
            url: MODEL_URL.to_owned(),
            sha256: MODEL_SHA256.to_owned(),
            size: MODEL_SIZE,
        }
    }

    fn resolve(env: &Env) -> anyhow::Result<Self> {
        Self::resolve_for(instrukt_core::BUILD, env)
    }

    /// Resolves the model source. Only development builds honor the loopback
    /// override triplet; release builds always use the pinned Hugging Face URL.
    fn resolve_for(build: BuildIdentity, env: &Env) -> anyhow::Result<Self> {
        if build != BuildIdentity::Development {
            return Ok(Self::production());
        }
        let url = env
            .get(MODEL_URL_ENV)
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let sha = env
            .get(MODEL_SHA256_ENV)
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let size = env
            .get(MODEL_SIZE_ENV)
            .map(str::trim)
            .filter(|value| !value.is_empty());
        match (url, sha, size) {
            (None, None, None) => Ok(Self::production()),
            (Some(url), Some(sha), Some(size)) => {
                validate_loopback_http(url)?;
                let sha = sha.to_ascii_lowercase();
                anyhow::ensure!(
                    sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()),
                    "`{MODEL_SHA256_ENV}` must be a 64-character hex SHA-256 digest"
                );
                let size = size.parse::<u64>().map_err(|_| {
                    anyhow::anyhow!("`{MODEL_SIZE_ENV}` must be a positive byte count")
                })?;
                anyhow::ensure!(size > 0, "`{MODEL_SIZE_ENV}` must be greater than zero");
                Ok(Self {
                    url: url.to_owned(),
                    sha256: sha,
                    size,
                })
            }
            _ => anyhow::bail!(
                "`{MODEL_URL_ENV}`, `{MODEL_SHA256_ENV}`, and `{MODEL_SIZE_ENV}` must all be set together"
            ),
        }
    }
}

/// Converges or checks the macOS local speech-to-text server while a company
/// home declares a connector, and withdraws the owned unit on unfiltered runs
/// when demand ends. A compile-time no-op on non-macOS platforms.
pub(super) fn converge(request: &Request<'_>, demand: &Demand, report: &mut Report) {
    if !cfg!(target_os = "macos") {
        return;
    }
    if !matches!(
        request.scope,
        InstallScope::All | InstallScope::Conversations
    ) {
        return;
    }
    if demand.conversations.is_empty() {
        if _nats::should_withdraw(request.scope, demand.complete)
            && _services::registered(request, ResourceKind::Transcription)
            && let Err(error) =
                _services::withdraw_named(request, ResourceKind::Transcription, true, report)
        {
            report.finding(ResourceKind::Transcription, error);
        }
        return;
    }
    if request.scheduler != Scheduler::Launchd {
        let cause = "the local speech-to-text server needs launchd on macOS; cron cannot keep a process running";
        report.resource(
            ResourceKind::Transcription,
            Disposition::Unmet,
            vec![],
            &demand.conversations,
            "no service manager keeps a process running",
        );
        report.finding(ResourceKind::Transcription, cause);
        return;
    }
    let before = report.resources.len();
    if let Err(error) = ensure(request, demand, report) {
        let detail = error.to_string();
        if !report.resources[before..]
            .iter()
            .any(|resource| resource.name == ResourceKind::Transcription)
        {
            report.resource(
                ResourceKind::Transcription,
                Disposition::Unmet,
                vec![],
                &demand.conversations,
                detail.clone(),
            );
        }
        report.finding(ResourceKind::Transcription, detail);
    }
}

fn ensure(request: &Request<'_>, demand: &Demand, report: &mut Report) -> anyhow::Result<()> {
    let (whisper_server, placed_program) = ensure_programs(request)?;
    let pin = ModelPin::resolve(request.env)?;
    let cache_dir = request.home.root().join("cache/transcription");
    let model_path = cache_dir.join(MODEL_FILE);
    let work_dir = cache_dir.join("work");
    let model_started = Instant::now();
    let placed_model = ensure_model(request, &cache_dir, &model_path, &pin)?;
    tracing::debug!(
        event = "transcription_model_checked",
        placed = placed_model,
        duration_ms = elapsed_ms(model_started),
    );

    let port_started = Instant::now();
    let existing_port = _services::transcription_port(request)?;
    let port = match existing_port {
        Some(port) => port,
        None if request.check => {
            anyhow::bail!("no owned speech-to-text unit is installed; run `instrukt install`");
        }
        None => std::net::TcpListener::bind(("127.0.0.1", 0))?
            .local_addr()?
            .port(),
    };
    tracing::debug!(
        event = "transcription_port_selected",
        port,
        reused = existing_port.is_some(),
        duration_ms = elapsed_ms(port_started),
    );

    let recreated_work_dir = if request.check {
        false
    } else {
        let existed = work_dir.is_dir();
        instrukt_core::fsx::create_dir_all(&work_dir)?;
        instrukt_core::fsx::set_permissions(&work_dir, std::fs::Permissions::from_mode(0o700))?;
        !existed
    };

    let expected_url = format!("http://127.0.0.1:{port}/v1");
    let config_matches = transcription_config_matches(request.home, &expected_url)?;
    let repaired_config = if !request.check && !config_matches {
        patch_global_transcription(request.home, &expected_url)?;
        true
    } else {
        false
    };

    let desired = _services::transcription(request, &whisper_server, port, &model_path, &work_dir);

    if request.check {
        let adjustment = if !work_dir.is_dir() {
            ReconcileAdjustment::Unmet(
                "speech-to-text working directory is missing; run `instrukt install`".to_owned(),
            )
        } else if !config_matches {
            ReconcileAdjustment::Unmet(
                "global `llm.transcription` does not match the owned speech-to-text server; run `instrukt install`"
                    .to_owned(),
            )
        } else if let Err(cause) = probe(port) {
            ReconcileAdjustment::Unmet(format!("{cause}; run `instrukt install`"))
        } else {
            ReconcileAdjustment::Normal
        };
        _services::reconcile_with(
            request,
            &desired,
            demand.complete,
            &demand.conversations,
            adjustment,
            report,
        )?;
        return Ok(());
    }

    let pre_probe_failed =
        if !placed_program && !placed_model && !recreated_work_dir && existing_port.is_some() {
            let pre_probe_started = Instant::now();
            match probe(port) {
                Ok(()) => {
                    tracing::debug!(
                        event = "transcription_pre_probe_succeeded",
                        port,
                        duration_ms = elapsed_ms(pre_probe_started),
                    );
                    false
                }
                Err(error) => {
                    tracing::debug!(
                        event = "transcription_pre_probe_failed",
                        port,
                        duration_ms = elapsed_ms(pre_probe_started),
                        %error,
                    );
                    true
                }
            }
        } else {
            false
        };
    let adjustment = if placed_program || placed_model || recreated_work_dir || pre_probe_failed {
        ReconcileAdjustment::RestartRequired
    } else if repaired_config {
        ReconcileAdjustment::ExternalRepair
    } else {
        ReconcileAdjustment::Normal
    };
    let reconcile_started = Instant::now();
    let started = _services::reconcile_with(
        request,
        &desired,
        demand.complete,
        &demand.conversations,
        adjustment,
        report,
    )?;
    tracing::debug!(
        event = "transcription_reconciled",
        port,
        started,
        duration_ms = elapsed_ms(reconcile_started),
    );

    if started {
        wait_for_probe(port)?;
    }
    Ok(())
}

fn ensure_programs(request: &Request<'_>) -> anyhow::Result<(PathBuf, bool)> {
    let whisper = _package::on_path("whisper-server", request.wake.path_env);
    let ffmpeg = _package::on_path("ffmpeg", request.wake.path_env);
    if let (Some(whisper), Some(_)) = (whisper.as_ref(), ffmpeg.as_ref()) {
        return Ok((whisper.clone(), false));
    }
    let missing: Vec<&str> = [
        whisper.is_none().then_some("whisper-server"),
        ffmpeg.is_none().then_some("ffmpeg"),
    ]
    .into_iter()
    .flatten()
    .collect();
    if request.check {
        anyhow::bail!(
            "{} not found on PATH; run `instrukt install`",
            missing.join(" and ")
        );
    }
    let Some(brew) = _package::on_path("brew", request.wake.path_env) else {
        anyhow::bail!(
            "{} not found on PATH and Homebrew (`brew`) is not installed; install Homebrew, or put `whisper-server` and `ffmpeg` on PATH, then run `instrukt install`",
            missing.join(" and ")
        );
    };
    let done = Invocation::program(
        &brew.display().to_string(),
        &["install", "whisper-cpp", "ffmpeg"],
    )
    .env("PATH", request.wake.path_env)
    .run(BREW_INSTALL_TIMEOUT)
    .map_err(|error| {
        anyhow::anyhow!(
            "running `brew install whisper-cpp ffmpeg` failed: {error}; resolve Homebrew and run `instrukt install`"
        )
    })?;
    if !done.success {
        let detail = if !done.stderr.trim().is_empty() {
            done.stderr.trim()
        } else {
            done.stdout.trim()
        };
        anyhow::bail!(
            "`brew install whisper-cpp ffmpeg` failed{}: resolve the Homebrew error and run `instrukt install`",
            if detail.is_empty() {
                String::new()
            } else {
                format!(": {detail}")
            }
        );
    }
    let whisper = _package::on_path("whisper-server", request.wake.path_env);
    let ffmpeg = _package::on_path("ffmpeg", request.wake.path_env);
    match (whisper, ffmpeg) {
        (Some(whisper), Some(_)) => Ok((whisper, true)),
        (whisper, ffmpeg) => {
            let still_missing: Vec<&str> = [
                whisper.is_none().then_some("whisper-server"),
                ffmpeg.is_none().then_some("ffmpeg"),
            ]
            .into_iter()
            .flatten()
            .collect();
            anyhow::bail!(
                "{} still not found on PATH after `brew install whisper-cpp ffmpeg`; ensure Homebrew's bin directory is on PATH and run `instrukt install`",
                still_missing.join(" and ")
            );
        }
    }
}

fn ensure_model(
    request: &Request<'_>,
    cache_dir: &Path,
    model_path: &Path,
    pin: &ModelPin,
) -> anyhow::Result<bool> {
    if verify_model_file(model_path, pin.size, &pin.sha256)? {
        return Ok(false);
    }
    if request.check {
        anyhow::bail!(
            "speech-to-text model {} is missing or does not match its pinned checksum; run `instrukt install`",
            model_path.display()
        );
    }
    download_model(cache_dir, model_path, pin, request.meter)?;
    Ok(true)
}

fn verify_model_file(
    path: &Path,
    expected_size: u64,
    expected_sha256: &str,
) -> anyhow::Result<bool> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    anyhow::ensure!(
        meta.is_file() && !meta.file_type().is_symlink(),
        "ownership conflict at {}; expected a regular model file",
        path.display()
    );
    if meta.len() != expected_size {
        return Ok(false);
    }
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; HASH_BUFFER_BYTES];
    let mut read_total: u64 = 0;
    loop {
        let count = file.read(&mut buf)?;
        if count == 0 {
            break;
        }
        read_total = read_total.saturating_add(count as u64);
        hasher.update(&buf[..count]);
    }
    Ok(read_total == expected_size && hex::encode(hasher.finalize()) == expected_sha256)
}

fn download_model(
    cache_dir: &Path,
    dest: &Path,
    pin: &ModelPin,
    meter: &instrukt_outside::CallMeter,
) -> anyhow::Result<()> {
    instrukt_core::fsx::create_dir_all(cache_dir)?;
    let mut staging = instrukt_core::fsx::temp_file_in(cache_dir)?;
    let call_key = instrukt_outside::CallKey::new(
        MODEL_SERVICE,
        instrukt_outside::http::origin_scope(&pin.url),
        _package::INSTALL_CALLER,
    );
    instrukt_outside::runtime::block_on(async {
        let client = instrukt_outside::http::build_client(&instrukt_outside::http::ClientConfig {
            follow_redirects: true,
            request_timeout: MODEL_DOWNLOAD_TIMEOUT,
            ..Default::default()
        })?;
        let mut response = instrukt_outside::http::send_metered(
            client.get(&pin.url),
            meter,
            &call_key,
            instrukt_outside::ChargeRule::AllCharged,
        )
        .await
        .map_err(|error| {
            anyhow::anyhow!(
                "downloading speech-to-text model failed: {}",
                error.without_url()
            )
        })?
        .error_for_status()
        .map_err(|error| {
            anyhow::anyhow!(
                "downloading speech-to-text model failed: {}",
                error.without_url()
            )
        })?;
        let mut hasher = Sha256::new();
        let mut written: u64 = 0;
        while let Some(chunk) = response.chunk().await.map_err(|error| {
            anyhow::anyhow!(
                "reading speech-to-text model stream failed: {}",
                error.without_url()
            )
        })? {
            written = written
                .checked_add(chunk.len() as u64)
                .ok_or_else(|| anyhow::anyhow!("speech-to-text model size overflow"))?;
            anyhow::ensure!(
                written <= pin.size,
                "speech-to-text model exceeded its pinned size of {} bytes; nothing was installed",
                pin.size
            );
            staging.write_all(&chunk)?;
            hasher.update(&chunk);
        }
        anyhow::ensure!(
            written == pin.size,
            "speech-to-text model download was incomplete ({written} of {} bytes); rerun `instrukt install`",
            pin.size
        );
        let actual = hex::encode(hasher.finalize());
        anyhow::ensure!(
            actual == pin.sha256,
            "speech-to-text model checksum mismatch (expected {}, got {actual}); nothing was installed",
            pin.sha256
        );
        staging.flush()?;
        anyhow::Ok(())
    })??;
    instrukt_core::fsx::persist(staging, dest).map_err(|error| {
        anyhow::anyhow!(
            "cannot place verified speech-to-text model at {}: {}",
            dest.display(),
            error.error
        )
    })?;
    remove_stale_models(cache_dir, dest)?;
    Ok(())
}

/// Removes any other regular files under `cache/transcription/` after placing
/// `keep` so only one model copy remains across pin updates, leaving `work/`
/// untouched.
fn remove_stale_models(cache_dir: &Path, keep: &Path) -> anyhow::Result<()> {
    for entry in std::fs::read_dir(cache_dir)? {
        let entry = entry?;
        let path = entry.path();
        if path == keep {
            continue;
        }
        if entry.file_type()?.is_file() {
            instrukt_core::fsx::remove_file(&path)?;
        }
    }
    Ok(())
}

fn transcription_config_matches(
    home: &instrukt_core::home::Home,
    expected_url: &str,
) -> anyhow::Result<bool> {
    Ok(matches!(
        config::inspect_global_transcription(home)?,
        LlmAdmission::Admitted(cfg)
            if cfg.url.as_str() == expected_url
                && cfg.model == MODEL_LABEL
                && cfg.api_key.is_none()
    ))
}

fn patch_global_transcription(
    home: &instrukt_core::home::Home,
    expected_url: &str,
) -> anyhow::Result<()> {
    let mut transcription = Mapping::new();
    transcription.insert("url".into(), Value::String(expected_url.to_owned()));
    transcription.insert("model".into(), Value::String(MODEL_LABEL.to_owned()));
    transcription.insert("api_key".into(), Value::Null);
    let mut llm = Mapping::new();
    llm.insert(LLM_TRANSCRIPTION_KEY.into(), Value::Mapping(transcription));
    let mut patch = Mapping::new();
    patch.insert(LLM_KEY.into(), Value::Mapping(llm));
    config::patch(
        home,
        &Layer::Global,
        &config::revision(home, &Layer::Global)?,
        &Value::Mapping(patch),
    )?;
    Ok(())
}

fn validate_loopback_http(raw: &str) -> anyhow::Result<()> {
    let parsed = url::Url::parse(raw).map_err(|_| {
        anyhow::anyhow!(
            "`{MODEL_URL_ENV}` must be a valid loopback http URL (http://127.0.0.1, http://localhost, or http://[::1])"
        )
    })?;
    let loopback_host = matches!(
        parsed.host_str(),
        Some("127.0.0.1" | "localhost" | "[::1]" | "::1")
    );
    anyhow::ensure!(
        parsed.scheme() == "http"
            && loopback_host
            && parsed.username().is_empty()
            && parsed.password().is_none(),
        "`{MODEL_URL_ENV}` may only name a loopback http URL without embedded credentials (http://127.0.0.1, http://localhost, or http://[::1])"
    );
    Ok(())
}

/// Generates a valid 16 kHz mono 16-bit PCM WAV of 0.25 s of silence
/// (44-byte header + 8,000 zero bytes) for the health probe.
fn silence_wav() -> Vec<u8> {
    const SAMPLE_RATE: u32 = 16_000;
    const CHANNELS: u16 = 1;
    const BITS_PER_SAMPLE: u16 = 16;
    const DATA_BYTES: u32 = 8_000;
    const BYTE_RATE: u32 = SAMPLE_RATE * (CHANNELS as u32) * (BITS_PER_SAMPLE as u32 / 8);
    const BLOCK_ALIGN: u16 = CHANNELS * (BITS_PER_SAMPLE / 8);

    let mut wav = Vec::with_capacity(44 + DATA_BYTES as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + DATA_BYTES).to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&CHANNELS.to_le_bytes());
    wav.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&BYTE_RATE.to_le_bytes());
    wav.extend_from_slice(&BLOCK_ALIGN.to_le_bytes());
    wav.extend_from_slice(&BITS_PER_SAMPLE.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&DATA_BYTES.to_le_bytes());
    wav.resize(44 + DATA_BYTES as usize, 0);
    wav
}

fn probe(port: u16) -> anyhow::Result<()> {
    let url = format!("http://127.0.0.1:{port}{INFERENCE_PATH}");
    let wav = silence_wav();
    instrukt_outside::runtime::block_on(async {
        let client = instrukt_outside::http::build_client(&instrukt_outside::http::ClientConfig {
            connect_timeout: PROBE_CONNECT_TIMEOUT,
            request_timeout: PROBE_REQUEST_TIMEOUT,
            follow_redirects: false,
            ..Default::default()
        })?;
        let part = reqwest::multipart::Part::bytes(wav)
            .file_name("probe.wav")
            .mime_str("audio/wav")?;
        let form = reqwest::multipart::Form::new()
            .part("file", part)
            .text("model", MODEL_LABEL)
            .text("response_format", "json");
        let response = client
            .post(&url)
            .multipart(form)
            .send()
            .await
            .map_err(|error| {
                anyhow::anyhow!(
                    "speech-to-text health probe failed: {}",
                    error.without_url()
                )
            })?;
        let status = response.status();
        let body = instrukt_outside::http::read_bounded_body(response, MAX_PROBE_BODY_BYTES)
            .await
            .map_err(|error| {
                anyhow::anyhow!("reading speech-to-text health probe response failed: {error}")
            })?;
        if status != reqwest::StatusCode::OK {
            let trimmed = String::from_utf8_lossy(&body).trim().to_owned();
            if trimmed.is_empty() {
                anyhow::bail!("speech-to-text server returned HTTP {status}");
            }
            anyhow::bail!("speech-to-text server returned HTTP {status}: {trimmed}");
        }
        let parsed: serde_json::Value = serde_json::from_slice(&body).map_err(|_| {
            anyhow::anyhow!("speech-to-text server returned non-JSON response to health probe")
        })?;
        anyhow::ensure!(
            parsed
                .get("text")
                .and_then(serde_json::Value::as_str)
                .is_some(),
            "speech-to-text server health probe response omitted string `text` field"
        );
        anyhow::Ok(())
    })?
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn wait_for_probe(port: u16) -> anyhow::Result<()> {
    let started = Instant::now();
    let mut attempt: u32 = 0;
    loop {
        attempt = attempt.saturating_add(1);
        let attempt_started = Instant::now();
        match probe(port) {
            Ok(()) => {
                tracing::debug!(
                    event = "transcription_probe_succeeded",
                    port,
                    attempt,
                    attempt_ms = elapsed_ms(attempt_started),
                    total_ms = elapsed_ms(started),
                );
                return Ok(());
            }
            Err(error) if started.elapsed() < START_WAIT => {
                tracing::debug!(
                    event = "transcription_probe_retry",
                    port,
                    attempt,
                    attempt_ms = elapsed_ms(attempt_started),
                    elapsed_ms = elapsed_ms(started),
                    %error,
                );
                std::thread::sleep(PROBE_POLL_INTERVAL);
            }
            Err(error) => {
                tracing::debug!(
                    event = "transcription_probe_failed",
                    port,
                    attempt,
                    attempt_ms = elapsed_ms(attempt_started),
                    elapsed_ms = elapsed_ms(started),
                    %error,
                );
                anyhow::bail!(
                    "local speech-to-text server did not answer on 127.0.0.1:{port} within {}s ({error}); run `brew upgrade whisper-cpp`, then `instrukt install`",
                    START_WAIT.as_secs()
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_wav_has_valid_16khz_mono_pcm_header_and_length() {
        let wav = silence_wav();
        assert_eq!(wav.len(), 44 + 8_000);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(
            u32::from_le_bytes(wav[4..8].try_into().unwrap()),
            36 + 8_000
        );
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(u16::from_le_bytes(wav[20..22].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(wav[22..24].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 16_000);
        assert_eq!(u16::from_le_bytes(wav[34..36].try_into().unwrap()), 16);
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 8_000);
        assert!(wav[44..].iter().all(|&b| b == 0));
    }

    #[test]
    fn dev_build_accepts_loopback_http_model_override() {
        let valid_sha = "a".repeat(64);
        let env = Env::from_pairs([
            (MODEL_URL_ENV, "http://127.0.0.1:9000/model.bin"),
            (MODEL_SHA256_ENV, valid_sha.as_str()),
            (MODEL_SIZE_ENV, "128"),
        ]);
        let pin = ModelPin::resolve_for(BuildIdentity::Development, &env).unwrap();
        assert_eq!(
            pin,
            ModelPin {
                url: "http://127.0.0.1:9000/model.bin".to_owned(),
                sha256: valid_sha,
                size: 128,
            }
        );
    }

    #[test]
    fn release_build_ignores_model_override_seam() {
        let valid_sha = "a".repeat(64);
        let env = Env::from_pairs([
            (MODEL_URL_ENV, "http://127.0.0.1:9000/model.bin"),
            (MODEL_SHA256_ENV, valid_sha.as_str()),
            (MODEL_SIZE_ENV, "128"),
        ]);
        let pin = ModelPin::resolve_for(BuildIdentity::Release, &env).unwrap();
        assert_eq!(pin, ModelPin::production());
    }

    #[test]
    fn dev_build_refuses_non_loopback_model_override() {
        let valid_sha = "a".repeat(64);
        let env = Env::from_pairs([
            (MODEL_URL_ENV, "http://example.com/model.bin"),
            (MODEL_SHA256_ENV, valid_sha.as_str()),
            (MODEL_SIZE_ENV, "128"),
        ]);
        assert!(ModelPin::resolve_for(BuildIdentity::Development, &env).is_err());
    }

    #[test]
    fn dev_build_refuses_userinfo_in_model_override() {
        let valid_sha = "a".repeat(64);
        let env = Env::from_pairs([
            (MODEL_URL_ENV, "http://user:pass@127.0.0.1:9000/model.bin"),
            (MODEL_SHA256_ENV, valid_sha.as_str()),
            (MODEL_SIZE_ENV, "128"),
        ]);
        assert!(ModelPin::resolve_for(BuildIdentity::Development, &env).is_err());
    }

    #[test]
    fn dev_build_refuses_incomplete_model_override_triplet() {
        let env = Env::from_pairs([(MODEL_URL_ENV, "http://127.0.0.1:9000/model.bin")]);
        assert!(ModelPin::resolve_for(BuildIdentity::Development, &env).is_err());
    }
}
