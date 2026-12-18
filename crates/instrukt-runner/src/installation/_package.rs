//! Provision `nats-server` from its pinned release without starting a
//! distribution-owned service.
use super::Request;
use crate::process::Invocation;
use std::{path::Path, path::PathBuf, time::Duration};

/// The pinned `nats-server` release: the vendor's checksum line for each
/// supported platform's archive, `<sha256>  nats-server-v<version>-<os>-<arch>.tar.gz`.
const NATS_SERVER_SUMS: &str = include_str!("nats-server.sha256");

/// The largest release archive a download accepts.
const NATS_ARCHIVE_LIMIT: usize = 64 << 20;

/// The pinned release's version, as its archives name it.
fn nats_server_pin() -> anyhow::Result<&'static str> {
    NATS_SERVER_SUMS
        .split_whitespace()
        .nth(1)
        .and_then(|asset| asset.strip_prefix("nats-server-v"))
        .and_then(|rest| rest.split('-').next())
        .ok_or_else(|| anyhow::anyhow!("the pinned nats-server checksums name no release"))
}

/// The numeric parts of a `major.minor.patch` version, optionally `v`-prefixed.
fn version_parts(text: &str) -> Option<[u64; 3]> {
    let mut parts = text.trim().trim_start_matches('v').split('.');
    let mut out = [0; 3];
    for slot in &mut out {
        *slot = parts.next()?.parse().ok()?;
    }
    Some(out)
}

/// Whether `executable` reports a version at or above the pin.
fn at_least_pin(executable: &Path, pin: &str) -> bool {
    let reported = Invocation::program(&executable.display().to_string(), &["--version"])
        .run(Duration::from_secs(10))
        .ok()
        .filter(|done| done.success)
        .and_then(|done| done.stdout.split_whitespace().last().map(str::to_owned));
    matches!(
        (reported.as_deref().and_then(version_parts), version_parts(pin)),
        (Some(found), Some(pinned)) if found >= pinned
    )
}

/// Read-only discovery of a sufficient `nats-server` executable: prefers a
/// `PATH` binary at or above the pinned version, else the home-managed pinned
/// binary under `state/nats/bin/<pin>/nats-server` only when it reports at
/// least the pinned version. Never writes or downloads anything.
pub(crate) fn find_nats_server(
    home: &instrukt_core::home::Home,
    path_env: &str,
) -> anyhow::Result<Option<PathBuf>> {
    let pin = nats_server_pin()?;
    if let Some(found) = on_path("nats-server", path_env)
        && at_least_pin(&found, pin)
    {
        return Ok(Some(found));
    }
    let installed = home
        .state_dir()
        .join("nats/bin")
        .join(pin)
        .join("nats-server");
    if installed.is_file() && at_least_pin(&installed, pin) {
        return Ok(Some(installed));
    }
    Ok(None)
}

/// The `nats-server` the local server runs: one on `PATH` at or above the
/// pin, else the pinned release under `state/nats/bin/<pin>/`, downloaded
/// and checked against its pinned sha256 when absent.
pub(super) fn nats_server(request: &Request<'_>) -> anyhow::Result<PathBuf> {
    let pin = nats_server_pin()?;
    if let Some(found) = find_nats_server(request.home, request.wake.path_env)? {
        return Ok(found);
    }
    let dir = request.home.state_dir().join("nats/bin").join(pin);
    let installed = dir.join("nats-server");
    if installed.is_file() {
        return Ok(installed);
    }
    anyhow::ensure!(
        !request.check,
        "nats-server {pin} is absent; run instrukt install"
    );
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        "linux" => "linux",
        other => anyhow::bail!(
            "nats-server is not provided for {other}; supply nats-server {pin} or later on PATH"
        ),
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "amd64",
        other => anyhow::bail!(
            "nats-server is not provided for {other}; supply nats-server {pin} or later on PATH"
        ),
    };
    let asset = format!("nats-server-v{pin}-{os}-{arch}.tar.gz");
    let expected = NATS_SERVER_SUMS
        .lines()
        .filter_map(|line| line.split_once("  "))
        .find(|(_, name)| *name == asset)
        .map(|(sum, _)| sum)
        .ok_or_else(|| anyhow::anyhow!("no pinned checksum for {asset}"))?;
    let url = format!("https://github.com/nats-io/nats-server/releases/download/v{pin}/{asset}");
    let call_key = instrukt_outside::CallKey::new("github", "https://github.com", INSTALL_CALLER);
    let archive = instrukt_outside::runtime::block_on(async {
        let client = instrukt_outside::http::build_client(&instrukt_outside::http::ClientConfig {
            request_timeout: Duration::from_secs(300),
            ..Default::default()
        })?;
        let response = instrukt_outside::http::send_metered(
            client.get(&url),
            request.meter,
            &call_key,
            instrukt_outside::ChargeRule::AllCharged,
        )
        .await?
        .error_for_status()?;
        anyhow::Ok(instrukt_outside::http::read_bounded_body(response, NATS_ARCHIVE_LIMIT).await?)
    })?
    .map_err(|error| anyhow::anyhow!("downloading {asset} failed: {error}; restore access to GitHub releases and rerun instrukt install"))?;
    use sha2::{Digest, Sha256};
    anyhow::ensure!(
        hex::encode(Sha256::digest(&archive)) == expected,
        "{asset} does not match its pinned checksum; nothing was installed. Rerun instrukt install to download it again, or supply nats-server {pin} or later on PATH"
    );
    instrukt_core::fsx::create_dir_all(&dir)?;
    let staging =
        instrukt_core::fsx::temp_dir_in(tempfile::Builder::new().prefix(".nats-server-"), &dir)?;
    let file = staging.path().join(&asset);
    instrukt_core::fsx::write(&file, &archive)?;
    // No gzip decoder is a dependency; the system tar is present on every
    // supported platform.
    let done = Invocation::program(
        "tar",
        &[
            "-xzf",
            &file.display().to_string(),
            "-C",
            &staging.path().display().to_string(),
        ],
    )
    .run(Duration::from_secs(60))?;
    let extracted = staging
        .path()
        .join(asset.trim_end_matches(".tar.gz"))
        .join("nats-server");
    anyhow::ensure!(
        done.success && extracted.is_file(),
        "extracting {asset} failed; rerun instrukt install"
    );
    instrukt_core::fsx::rename(&extracted, &installed)?;
    Ok(installed)
}
/// Command-path caller name recorded on outside-call meters during `instrukt install`.
pub(super) const INSTALL_CALLER: &str = "install";

pub(super) fn on_path(name: &str, path_env: &str) -> Option<PathBuf> {
    std::env::split_paths(path_env)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}
#[cfg(test)]
mod tests {
    use super::version_parts;

    #[test]
    fn a_later_release_outranks_the_pin_by_number_not_by_text() {
        assert!(version_parts("v2.15.10") > version_parts("2.15.3"));
    }
}
