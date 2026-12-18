//! Host tool discovery, private-`CARGO_HOME` toolchain verification, and
//! phased disk-headroom checks for local `edge` self-updates
//! (`project/instrukt/spec/domain/runner`, Preparing a local candidate).

use std::num::NonZeroU64;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use instrukt_core::config::{Admitted, Env};
use instrukt_core::fsx;
use instrukt_core::home::Home;

use crate::backup::{HEADROOM_FLOOR_BYTES, available_bytes, existing_ancestor};
use crate::installation::find_nats_server;

use super::_state::{ToolchainPinContent, ToolchainPinFile};

/// Safety margin kept above [`HEADROOM_FLOOR_BYTES`] during local verification
/// and build phases, exceeding three waves of four observed large compilation
/// outputs.
pub(crate) const SAFETY_MARGIN_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Maximum interval between free-space samples while running heavy Cargo phases.
pub(crate) const DISK_POLL_INTERVAL: Duration = Duration::from_millis(250);

/// Initial source-acquisition write budget before `Cargo.lock` is inspected.
pub(crate) const SOURCE_FETCH_ESTIMATE_BYTES: u64 = 64 * 1024 * 1024;

const PROBE_TIMEOUT: Duration = Duration::from_secs(15);

/// Verified host executables and native target triple discovered strictly from
/// absolute trusted `PATH` directories outside any adopted checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HostToolchain {
    pub git: PathBuf,
    pub python3: PathBuf,
    pub cargo: PathBuf,
    pub rustc: PathBuf,
    pub rustdoc: PathBuf,
    pub linker: PathBuf,
    pub nats_server: PathBuf,
    pub host_triple: String,
    pub trusted_path: String,
}

/// Outcome of probing host build and verification prerequisites without
/// writing to live installation paths or triggering network downloads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HostToolsOutcome {
    /// Complete host toolchain and verification prerequisites verified cleanly.
    Ready(Box<HostToolchain>),
    /// No usable Rust toolchain is installed on this computer: remain on
    /// published-only `edge` updates without recording an install failure.
    NoRustToolchain,
    /// Rust is present, but a required build or verification prerequisite
    /// (`git`, `python3`, `rustdoc`, linker, `nats-server`, or private-home
    /// execution) is missing or broken.
    BlockedPrerequisite(String),
}

/// Result of a phased disk-headroom check on a scratch or destination volume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DiskHeadroomError {
    Insufficient {
        available_bytes: u64,
        required_bytes: NonZeroU64,
    },
    Unreadable(String),
}

/// Computes the minimum free bytes required on a volume before starting a phase
/// that expects up to `estimated_write_bytes`.
pub(crate) fn phase_required_bytes(estimated_write_bytes: u64) -> u64 {
    HEADROOM_FLOOR_BYTES
        .saturating_add(estimated_write_bytes)
        .saturating_add(SAFETY_MARGIN_BYTES)
}

/// Computes the free-space threshold required before retrying the same failed
/// canonical tip after an in-flight disk exhaustion from `starting_free_bytes`.
pub(crate) fn retry_required_after_exhaustion(starting_free_bytes: u64) -> NonZeroU64 {
    NonZeroU64::new(starting_free_bytes.saturating_add(SAFETY_MARGIN_BYTES))
        .unwrap_or(NonZeroU64::MIN)
}

/// Estimates bounded disk writes for `cargo fetch` based on locked package count.
pub(crate) fn estimate_fetch_bytes(lockfile_packages: usize) -> u64 {
    if lockfile_packages == 0 {
        16 * 1024 * 1024
    } else {
        (lockfile_packages as u64)
            .saturating_mul(4 * 1024 * 1024)
            .clamp(64 * 1024 * 1024, 2 * 1024 * 1024 * 1024)
    }
}

/// Estimates bounded disk writes for `cargo test --workspace` based on locked
/// package count.
pub(crate) fn estimate_test_bytes(lockfile_packages: usize) -> u64 {
    if lockfile_packages == 0 {
        256 * 1024 * 1024
    } else {
        (lockfile_packages as u64)
            .saturating_mul(40 * 1024 * 1024)
            .clamp(512 * 1024 * 1024, 20 * 1024 * 1024 * 1024)
    }
}

/// Estimates bounded disk writes for `cargo build --release --bin instrukt`
/// (after reclaiming test outputs) based on locked package count.
pub(crate) fn estimate_release_bytes(lockfile_packages: usize) -> u64 {
    if lockfile_packages == 0 {
        256 * 1024 * 1024
    } else {
        (lockfile_packages as u64)
            .saturating_mul(25 * 1024 * 1024)
            .clamp(512 * 1024 * 1024, 14 * 1024 * 1024 * 1024)
    }
}

/// Counts external `[[package]]` entries in `Cargo.lock` (excluding workspace
/// members without a `source =` line) for phased disk-budget sizing.
pub(crate) fn count_lockfile_packages(workspace_root: &Path) -> Result<usize, String> {
    let text = std::fs::read_to_string(workspace_root.join("Cargo.lock"))
        .map_err(|err| format!("unable to read pinned Cargo.lock for disk sizing: {err}"))?;
    Ok(text
        .lines()
        .filter(|line| line.trim_start().starts_with("source = "))
        .count())
}

/// Returns current available unprivileged bytes on the filesystem containing
/// `path` (resolving its nearest existing ancestor).
pub(crate) fn available_bytes_for(path: &Path) -> Result<u64, String> {
    let ancestor = existing_ancestor(path)
        .map_err(|err| format!("unable to locate volume ancestor for disk check: {err}"))?;
    available_bytes(&ancestor).map_err(|err| format!("unable to read volume free space: {err}"))
}

/// Verifies that the volume containing `path` has at least
/// `HEADROOM_FLOOR_BYTES + estimated_write_bytes + SAFETY_MARGIN_BYTES` free
/// and returns the observed available bytes on success.
pub(crate) fn check_volume_headroom(
    path: &Path,
    estimated_write_bytes: u64,
) -> Result<u64, DiskHeadroomError> {
    let required = phase_required_bytes(estimated_write_bytes);
    let available = available_bytes_for(path).map_err(DiskHeadroomError::Unreadable)?;
    if available < required {
        return Err(DiskHeadroomError::Insufficient {
            available_bytes: available,
            required_bytes: NonZeroU64::new(required).unwrap_or(NonZeroU64::MIN),
        });
    }
    Ok(available)
}

#[cfg(test)]
pub(crate) fn check_volume_headroom_with_floor(
    path: &Path,
    estimated_write_bytes: u64,
    floor_bytes: u64,
) -> Result<u64, DiskHeadroomError> {
    let available = available_bytes_for(path).map_err(DiskHeadroomError::Unreadable)?;
    let required = floor_bytes
        .saturating_add(estimated_write_bytes)
        .saturating_add(SAFETY_MARGIN_BYTES);
    if available < required {
        return Err(DiskHeadroomError::Insufficient {
            available_bytes: available,
            required_bytes: NonZeroU64::new(required).unwrap_or(NonZeroU64::MIN),
        });
    }
    Ok(available)
}

/// Probes host build and verification executables from absolute trusted `PATH`
/// directories outside any adopted checkout, verifying that `cargo` and `rustc`
/// execute cleanly under a private `CARGO_HOME` and resolving the native host
/// triple.
pub(crate) fn probe_host_tools(home: &Home, env: &Env, admitted: &Admitted) -> HostToolsOutcome {
    let excluded_roots: Vec<PathBuf> = admitted
        .projects()
        .iter()
        .filter_map(|p| {
            std::fs::canonicalize(&p.checkout)
                .ok()
                .or_else(|| Some(p.checkout.clone()))
        })
        .collect();
    let Some(raw_path) = env.get("PATH").filter(|value| !value.trim().is_empty()) else {
        return HostToolsOutcome::BlockedPrerequisite(
            "local edge build prerequisite missing: `PATH` is absent or empty".into(),
        );
    };
    let trusted_dirs = filter_trusted_path_dirs(raw_path, &excluded_roots);
    let trusted_path = match join_paths(&trusted_dirs) {
        Ok(path) => path,
        Err(reason) => return HostToolsOutcome::BlockedPrerequisite(reason),
    };

    let cargo = find_trusted_executable("cargo", &trusted_dirs, &excluded_roots);
    let rustc = find_trusted_executable("rustc", &trusted_dirs, &excluded_roots);
    let (cargo, rustc) = match (cargo, rustc) {
        (None, None) => return HostToolsOutcome::NoRustToolchain,
        (Some(_), None) => {
            return HostToolsOutcome::BlockedPrerequisite(
                "local edge build prerequisite missing: `rustc` not found alongside `cargo`".into(),
            );
        }
        (None, Some(_)) => {
            return HostToolsOutcome::BlockedPrerequisite(
                "local edge build prerequisite missing: `cargo` not found alongside `rustc`".into(),
            );
        }
        (Some(cargo), Some(rustc)) => (cargo, rustc),
    };

    let probe_dir = match fsx::temp_dir(tempfile::Builder::new().prefix("instrukt-tool-probe-")) {
        Ok(dir) => dir,
        Err(err) => {
            return HostToolsOutcome::BlockedPrerequisite(format!(
                "unable to create temporary probe directory: {err}"
            ));
        }
    };
    if let Err(err) = fsx::set_permissions(probe_dir.path(), std::fs::Permissions::from_mode(0o700))
    {
        return HostToolsOutcome::BlockedPrerequisite(format!(
            "unable to restrict tool probe directory permissions: {err}"
        ));
    }
    let private_cargo_home = probe_dir.path().join("cargo-home");
    if let Err(err) = fsx::create_dir_all(&private_cargo_home) {
        return HostToolsOutcome::BlockedPrerequisite(format!(
            "unable to prepare private CARGO_HOME for tool probe: {err}"
        ));
    }

    let rustc_out = match run_tool_probe(
        &rustc,
        &["-vV"],
        env,
        &trusted_path,
        &private_cargo_home,
        probe_dir.path(),
    ) {
        Ok(out) => out,
        Err(reason) => return HostToolsOutcome::BlockedPrerequisite(reason),
    };
    if !rustc_out.status.success() {
        let stderr = String::from_utf8_lossy(&rustc_out.stderr);
        if is_missing_rustup_toolchain(&stderr) {
            return HostToolsOutcome::NoRustToolchain;
        }
        return HostToolsOutcome::BlockedPrerequisite(format!(
            "`rustc -vV` failed under private CARGO_HOME (exit {:?})",
            rustc_out.status.code()
        ));
    }
    let Some(host_triple) = parse_rustc_host_triple(&String::from_utf8_lossy(&rustc_out.stdout))
    else {
        return HostToolsOutcome::BlockedPrerequisite(
            "`rustc -vV` did not report a valid host target triple".into(),
        );
    };

    match run_tool_probe(
        &cargo,
        &["--version"],
        env,
        &trusted_path,
        &private_cargo_home,
        probe_dir.path(),
    ) {
        Ok(out) if out.status.success() => {}
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            if is_missing_rustup_toolchain(&stderr) {
                return HostToolsOutcome::NoRustToolchain;
            }
            return HostToolsOutcome::BlockedPrerequisite(format!(
                "`cargo --version` failed under private CARGO_HOME (exit {:?})",
                out.status.code()
            ));
        }
        Err(reason) => return HostToolsOutcome::BlockedPrerequisite(reason),
    }

    let Some(rustdoc) = find_trusted_executable("rustdoc", &trusted_dirs, &excluded_roots) else {
        return HostToolsOutcome::BlockedPrerequisite(
            "local edge build prerequisite missing: `rustdoc` not found on trusted PATH".into(),
        );
    };
    match run_tool_probe(
        &rustdoc,
        &["--version"],
        env,
        &trusted_path,
        &private_cargo_home,
        probe_dir.path(),
    ) {
        Ok(out) if out.status.success() => {}
        Ok(out) => {
            return HostToolsOutcome::BlockedPrerequisite(format!(
                "`rustdoc --version` failed under private CARGO_HOME (exit {:?})",
                out.status.code()
            ));
        }
        Err(reason) => return HostToolsOutcome::BlockedPrerequisite(reason),
    }

    let Some(linker) = find_trusted_executable("cc", &trusted_dirs, &excluded_roots) else {
        return HostToolsOutcome::BlockedPrerequisite(
            "local edge build prerequisite missing: C linker `cc` not found on trusted PATH".into(),
        );
    };
    let Some(git) = find_trusted_executable("git", &trusted_dirs, &excluded_roots) else {
        return HostToolsOutcome::BlockedPrerequisite(
            "local edge build prerequisite missing: `git` not found on trusted PATH".into(),
        );
    };
    let Some(python3) = find_trusted_executable("python3", &trusted_dirs, &excluded_roots) else {
        return HostToolsOutcome::BlockedPrerequisite(
            "local edge build prerequisite missing: `python3` not found on trusted PATH".into(),
        );
    };

    let nats_server = match find_nats_server(home, &trusted_path) {
        Ok(Some(path)) if !is_inside_any(&path, &excluded_roots) => path,
        Ok(Some(_)) => {
            return HostToolsOutcome::BlockedPrerequisite(
                "local edge verification prerequisite refused: `nats-server` resolves inside an adopted checkout".into(),
            );
        }
        Ok(None) => {
            return HostToolsOutcome::BlockedPrerequisite(
                "local edge verification prerequisite missing: `nats-server` at pinned version not found (run `instrukt install`)".into(),
            );
        }
        Err(err) => {
            return HostToolsOutcome::BlockedPrerequisite(format!(
                "local edge verification prerequisite error checking `nats-server`: {err}"
            ));
        }
    };

    HostToolsOutcome::Ready(Box::new(HostToolchain {
        git,
        python3,
        cargo,
        rustc,
        rustdoc,
        linker,
        nats_server,
        host_triple,
        trusted_path,
    }))
}

fn filter_trusted_path_dirs(raw_path: &str, excluded_roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for dir in std::env::split_paths(raw_path) {
        if !dir.is_absolute() || !dir.is_dir() {
            continue;
        }
        if is_inside_any(&dir, excluded_roots) {
            continue;
        }
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

/// Captures a bounded `rust-toolchain.toml` or `rust-toolchain` override file
/// from a clean materialized source tree so subsequent due passes can recheck
/// pinned toolchain availability locally without re-fetching canonical source.
pub(crate) fn read_toolchain_pin(
    src_dir: &Path,
) -> Option<(ToolchainPinFile, ToolchainPinContent)> {
    for file in [
        ToolchainPinFile::RustToolchainToml,
        ToolchainPinFile::RustToolchain,
    ] {
        let path = src_dir.join(file.file_name());
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.file_type().is_symlink() {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return None;
        };
        return ToolchainPinContent::parse(raw).ok().map(|c| (file, c));
    }
    None
}

/// Rechecks a captured canonical toolchain pin locally in a fresh owner-only
/// temporary directory with `RUSTUP_AUTO_INSTALL=0` and zero network or Git I/O.
pub(crate) fn verify_pinned_toolchain_pin(
    tc: &HostToolchain,
    env: &Env,
    file: ToolchainPinFile,
    content: &str,
) -> Result<String, String> {
    let probe_dir = fsx::temp_dir(tempfile::Builder::new().prefix("instrukt-pin-probe-"))
        .map_err(|err| format!("failed to prepare local toolchain pin probe directory: {err}"))?;
    fsx::set_permissions(probe_dir.path(), std::fs::Permissions::from_mode(0o700)).map_err(
        |err| format!("failed to restrict local toolchain pin probe permissions: {err}"),
    )?;
    let cargo_home = probe_dir.path().join("cargo-home");
    let tmp_dir = probe_dir.path().join("tmp");
    for dir in [&cargo_home, &tmp_dir] {
        fsx::create_dir_all(dir)
            .map_err(|err| format!("failed to prepare local toolchain pin probe subdir: {err}"))?;
        fsx::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|err| format!("failed to restrict local toolchain pin probe subdir: {err}"))?;
    }
    fsx::write(probe_dir.path().join(file.file_name()), content.as_bytes())
        .map_err(|err| format!("failed to write captured toolchain pin file: {err}"))?;
    verify_pinned_toolchain(tc, env, probe_dir.path(), &cargo_home, &tmp_dir)
}

/// Verifies that the Rust toolchain selected by `materialized_src` (including
/// any `rust-toolchain.toml` pin) is already installed on this host without
/// allowing `rustup` to auto-install toolchains or components. Returns the
/// pinned `rustc` host target triple on success.
pub(crate) fn verify_pinned_toolchain(
    tc: &HostToolchain,
    env: &Env,
    materialized_src: &Path,
    private_cargo_home: &Path,
    tmp_dir: &Path,
) -> Result<String, String> {
    let rustc_out = run_tool_probe_with_tmp(
        &tc.rustc,
        &["-vV"],
        env,
        &tc.trusted_path,
        private_cargo_home,
        materialized_src,
        tmp_dir,
    )?;
    if !rustc_out.status.success() {
        let stderr = String::from_utf8_lossy(&rustc_out.stderr);
        if is_missing_rustup_toolchain(&stderr) {
            return Err(
                "pinned Rust toolchain required by canonical main is not installed on this host"
                    .into(),
            );
        }
        return Err(format!(
            "pinned `rustc -vV` failed inside canonical source (exit {:?})",
            rustc_out.status.code()
        ));
    }
    let host_triple = parse_rustc_host_triple(&String::from_utf8_lossy(&rustc_out.stdout))
        .ok_or_else(|| "pinned `rustc -vV` did not report a valid host target triple".to_owned())?;

    for (name, program) in [("cargo", &tc.cargo), ("rustdoc", &tc.rustdoc)] {
        let out = run_tool_probe_with_tmp(
            program,
            &["--version"],
            env,
            &tc.trusted_path,
            private_cargo_home,
            materialized_src,
            tmp_dir,
        )?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            if is_missing_rustup_toolchain(&stderr) {
                return Err(format!(
                    "pinned Rust toolchain component `{name}` required by canonical main is not installed on this host"
                ));
            }
            return Err(format!(
                "pinned `{name} --version` failed inside canonical source (exit {:?})",
                out.status.code()
            ));
        }
    }

    Ok(host_triple)
}

fn join_paths(dirs: &[PathBuf]) -> Result<String, String> {
    let joined = std::env::join_paths(dirs)
        .map_err(|err| format!("unable to join trusted PATH directories: {err}"))?;
    Ok(joined.to_string_lossy().into_owned())
}

fn find_trusted_executable(
    name: &str,
    trusted_dirs: &[PathBuf],
    excluded_roots: &[PathBuf],
) -> Option<PathBuf> {
    for dir in trusted_dirs {
        let candidate = dir.join(name);
        if is_executable_file(&candidate) && !is_inside_any(&candidate, excluded_roots) {
            return Some(candidate);
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|meta| meta.is_file() && (meta.permissions().mode() & 0o111) != 0)
        .unwrap_or(false)
}

fn is_inside_any(path: &Path, excluded_roots: &[PathBuf]) -> bool {
    let canonical = std::fs::canonicalize(path).ok();
    excluded_roots.iter().any(|root| {
        path.starts_with(root)
            || canonical
                .as_ref()
                .is_some_and(|resolved| resolved.starts_with(root))
    })
}

fn run_tool_probe(
    program: &Path,
    args: &[&str],
    env: &Env,
    trusted_path: &str,
    private_cargo_home: &Path,
    cwd: &Path,
) -> Result<std::process::Output, String> {
    run_tool_probe_with_tmp(
        program,
        args,
        env,
        trusted_path,
        private_cargo_home,
        cwd,
        cwd,
    )
}

fn run_tool_probe_with_tmp(
    program: &Path,
    args: &[&str],
    env: &Env,
    trusted_path: &str,
    private_cargo_home: &Path,
    cwd: &Path,
    tmp_dir: &Path,
) -> Result<std::process::Output, String> {
    // External host toolchain binaries are probed with a clean environment,
    // `RUSTUP_AUTO_INSTALL=0`, and a private CARGO_HOME so rustup proxies
    // resolve already-installed toolchains without downloading anything or
    // reading developer Cargo config or credentials.
    let mut cmd = Command::new(program);
    cmd.args(args)
        .current_dir(cwd)
        .env_clear()
        .env("PATH", trusted_path)
        .env("CARGO_HOME", private_cargo_home)
        .env("RUSTUP_AUTO_INSTALL", "0")
        .env("TMPDIR", tmp_dir)
        .env("LC_ALL", "C");
    for key in ["HOME", "USER", "LOGNAME", "RUSTUP_HOME"] {
        if let Some(val) = env.get(key) {
            cmd.env(key, val);
        }
    }
    instrukt_core::process::output(&mut cmd, None, PROBE_TIMEOUT)
        .map_err(|err| format!("failed to probe `{}`: {err}", program.display()))
}

fn is_missing_rustup_toolchain(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("no default is configured")
        || lower.contains("no default toolchain configured")
        || lower.contains("is not installed")
        || lower.contains("auto-install is disabled")
}

fn parse_rustc_host_triple(stdout: &str) -> Option<String> {
    stdout.lines().find_map(|line| {
        let rest = line.strip_prefix("host:")?.trim();
        (!rest.is_empty()
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
        .then(|| rest.to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_headroom_enforces_floor_phased_estimates_and_retry_threshold() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            phase_required_bytes(1024),
            HEADROOM_FLOOR_BYTES + SAFETY_MARGIN_BYTES + 1024
        );
        assert_eq!(
            retry_required_after_exhaustion(30 * 1024 * 1024 * 1024).get(),
            30 * 1024 * 1024 * 1024 + SAFETY_MARGIN_BYTES
        );
        assert!(estimate_test_bytes(0) < estimate_test_bytes(400));
        assert!(estimate_release_bytes(0) < estimate_release_bytes(400));

        let err = check_volume_headroom_with_floor(dir.path(), 1024, u64::MAX - 4096).unwrap_err();
        assert!(matches!(err, DiskHeadroomError::Insufficient { .. }));
    }

    #[test]
    fn count_lockfile_packages_errors_when_lockfile_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        assert!(count_lockfile_packages(dir.path()).is_err());
    }

    #[test]
    fn count_lockfile_packages_counts_only_external_source_entries() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("Cargo.lock"),
            "[[package]]\nname = \"instrukt\"\nversion = \"0.1.0\"\n\n[[package]]\nname = \"serde\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n",
        )
        .unwrap();
        assert_eq!(count_lockfile_packages(dir.path()).unwrap(), 1);
    }

    #[test]
    fn missing_path_refuses_as_blocked_prerequisite() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.state_dir()).unwrap();
        let yaml = format!(
            "schema_version: {}\nchannel: edge\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        );
        fsx::atomic_write(&home.global_config(), yaml.as_bytes()).unwrap();
        let admitted = Admitted::load(&home).unwrap().generation;
        let env = Env::from_pairs(std::iter::empty::<(&str, &str)>());
        assert!(matches!(
            probe_host_tools(&home, &env, &admitted),
            HostToolsOutcome::BlockedPrerequisite(_)
        ));
    }

    #[test]
    fn parse_rustc_host_triple_extracts_valid_host_line() {
        assert_eq!(
            parse_rustc_host_triple("rustc 1.99.1\nhost: aarch64-apple-darwin\n").as_deref(),
            Some("aarch64-apple-darwin")
        );
    }

    #[test]
    fn parse_rustc_host_triple_returns_none_when_host_line_missing() {
        assert_eq!(parse_rustc_host_triple("rustc 1.99.1\n"), None);
    }

    #[test]
    fn is_missing_rustup_toolchain_detects_disabled_auto_install() {
        assert!(is_missing_rustup_toolchain(
            "error: toolchain '1.99.1' is not installed (auto-install is disabled)"
        ));
    }

    #[test]
    fn is_missing_rustup_toolchain_ignores_unrelated_compiler_error() {
        assert!(!is_missing_rustup_toolchain(
            "error: unexpected linker failure"
        ));
    }
}
