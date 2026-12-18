//! Supervised host verification and release compilation of a pinned canonical
//! `main` revision (`project/instrukt/spec/domain/runner`, Host verification
//! and Build authority).
//!
//! External `python3` and `cargo` executables are required here because host
//! verification runs the repository's isolated test launcher
//! (`scripts/with-runtime-homes.py`) and compiles the pinned Rust workspace
//! with locked dependencies and the host's installed toolchain.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use instrukt_core::config::Env;
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::CommitSha;
use instrukt_core::process::{Limit, spawn};
use instrukt_outside::{CallKey, CallMeter};
use semver::Version;
use serde::Deserialize;

use super::_admit::parse_build_identity;
use super::_checkout::PrivateCanonicalRepo;
use super::_host::{
    DISK_POLL_INTERVAL, DiskHeadroomError, HostToolchain, SAFETY_MARGIN_BYTES, available_bytes_for,
    check_volume_headroom, count_lockfile_packages, estimate_fetch_bytes, estimate_release_bytes,
    estimate_test_bytes, retry_required_after_exhaustion,
};
use super::_install::InstallDestination;
use super::_state::LocalFailureCause;
use crate::backup::HEADROOM_FLOOR_BYTES;

/// Monotonic wall-clock ceiling spanning local acquisition, verification,
/// release compilation, and final revalidation (`3 hours`).
pub(crate) const LOCAL_BUILD_LIMIT: Duration = Duration::from_secs(3 * 60 * 60);

/// Caller identifier recorded on `CallMeter` for online Cargo dependency fetches.
pub(crate) const CARGO_CALLER: &str = "runner.self_update.cargo";

/// Home-private staging directory prefix under `state/` (also excluded by home
/// backup snapshots in `backup/_snapshot.rs`).
pub(crate) const STAGING_PREFIX: &str = ".self-update-staging-local-";

/// Maximum tail bytes retained from child stdout/stderr streams so verbose
/// build or test logs stay bounded in memory.
const MAX_CAPTURED_OUTPUT_BYTES: usize = 64 * 1024;

/// Poll cadence while supervising an active child process group.
const MONITOR_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Maximum parallelism granted to host Cargo builds and test runs.
const MAX_LOCAL_PARALLELISM: usize = 4;

/// RAII staging guard ensuring private local build directories are removed on
/// every exit path.
pub(crate) struct LocalStagingGuard {
    dir: tempfile::TempDir,
    child_tmp: Option<tempfile::TempDir>,
}

impl LocalStagingGuard {
    pub(crate) fn new(home: &Home, env: &Env) -> Result<Self, String> {
        fsx::create_dir_all(home.state_dir())
            .map_err(|err| format!("failed to prepare state directory for local staging: {err}"))?;
        let dir = fsx::temp_dir_in(
            tempfile::Builder::new().prefix(STAGING_PREFIX),
            home.state_dir(),
        )
        .map_err(|err| format!("failed to create private local staging directory: {err}"))?;
        let tmp_parent = env
            .get("TMPDIR")
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
            .unwrap_or_else(std::env::temp_dir);
        let child_tmp = fsx::temp_dir_in(
            tempfile::Builder::new().prefix("instrukt-self-update-tmp-"),
            &tmp_parent,
        )
        .ok();
        Ok(Self { dir, child_tmp })
    }

    pub(crate) fn path(&self) -> &Path {
        self.dir.path()
    }

    pub(crate) fn child_tmp_path(&self) -> PathBuf {
        self.child_tmp
            .as_ref()
            .map(|d| d.path().to_path_buf())
            .unwrap_or_else(|| self.dir.path().join("tmp"))
    }
}

/// Reaps demonstrably abandoned private local-build staging directories for
/// `home` while `state/self-update.lock` is held. Never sweeps arbitrary temp
/// prefixes outside `home.state_dir()`.
pub(crate) fn reap_abandoned_staging(home: &Home) {
    let state_dir = home.state_dir();
    let Ok(entries) = std::fs::read_dir(&state_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.starts_with(STAGING_PREFIX) {
            continue;
        }
        let path = entry.path();
        if let Err(err) = fsx::remove_dir_all(&path) {
            tracing::warn!(
                event = "self_update_abandoned_staging_reap_failed",
                name = %name_str,
                %err,
            );
        }
    }
}

/// Verified locally built binary ready for post-build revalidation and swap.
pub(crate) struct StagedLocalArtifact {
    pub binary_path: PathBuf,
    pub binary_size: u64,
    pub expected_identity: String,
    pub _staging: LocalStagingGuard,
}

/// Result of running the pinned host verification suite and release build.
pub(crate) enum LocalBuildOutcome {
    Ready(Box<StagedLocalArtifact>),
    Failed {
        cause: LocalFailureCause,
        reason: String,
    },
    TemporaryUnavailable(String),
}

/// Parameters for one host verification + release compilation pass.
pub(crate) struct LocalBuildRequest<'a> {
    pub commit: &'a CommitSha,
    pub active_core: &'a Version,
    pub toolchain: &'a HostToolchain,
    pub destination: &'a InstallDestination,
    pub env: &'a Env,
    pub meter: Option<&'a CallMeter>,
    pub limit: Limit,
}

/// Executes the complete pinned local verification and build pipeline:
/// 1. Clean detached materialization #1 (`src-test`).
/// 2. Single online `cargo fetch --locked --target <host-triple>` into a fresh
///    private `CARGO_HOME`.
/// 3. Offline `cargo metadata` version discovery + SemVer core floor check.
/// 4. Offline `scripts/with-runtime-homes.py cargo test --locked --offline --workspace`
///    under development identity with 250ms disk headroom monitoring.
/// 5. Reclamation of test target directory.
/// 6. Fresh clean detached materialization #2 (`src-build`).
/// 7. Offline `cargo build --locked --offline --release --bin instrukt` with
///    `INSTRUKT_LOCAL_SHA` and (only for live destinations) `INSTRUKT_RELEASE_BUILD=local`
///    + `INSTRUKT_LOCAL_SOURCE_ROOT`.
pub(crate) fn build_and_verify_local(
    repo: &PrivateCanonicalRepo,
    staging: LocalStagingGuard,
    req: &LocalBuildRequest<'_>,
) -> LocalBuildOutcome {
    let staging_root = staging.path().to_path_buf();
    let cargo_home = staging_root.join("cargo-home");
    let target_test = staging_root.join("target-test");
    let target_release = staging_root.join("target-release");
    let tools_bin = staging_root.join("tools-bin");
    let child_tmp = staging.child_tmp_path();
    let src_test = staging_root.join("src-test");
    let src_build = staging_root.join("src-build");

    for dir in [
        &cargo_home,
        &target_test,
        &target_release,
        &tools_bin,
        &child_tmp,
    ] {
        if let Err(err) = fsx::create_dir_all(dir) {
            return LocalBuildOutcome::Failed {
                cause: LocalFailureCause::Build,
                reason: format!("failed to prepare private local build directory: {err}"),
            };
        }
    }

    if let Err(reason) = populate_tools_bin(&tools_bin, req.toolchain) {
        return LocalBuildOutcome::Failed {
            cause: LocalFailureCause::Preflight,
            reason,
        };
    }
    let build_path = format!("{}:{}", tools_bin.display(), req.toolchain.trusted_path);
    let jobs = local_parallelism();
    let clean_test_env = CleanEnv {
        env: req.env,
        path_env: &build_path,
        cargo_home: &cargo_home,
        target_dir: &target_test,
        tmp_dir: &child_tmp,
        jobs,
    };

    // 1. Materialize clean detached source #1 for dependency fetch and tests.
    if let Err(reason) = repo.materialize_detached_checkout(req.commit, &src_test, req.limit) {
        return LocalBuildOutcome::Failed {
            cause: LocalFailureCause::Build,
            reason: format!("failed to materialize pinned canonical source: {reason}"),
        };
    }

    let pkg_count = count_lockfile_packages(&src_test);

    // 2. Single online `cargo fetch --locked --target <host-triple>`.
    let fetch_starting_free =
        match check_volume_headroom(&staging_root, estimate_fetch_bytes(pkg_count)) {
            Ok(avail) => avail,
            Err(DiskHeadroomError::Insufficient { required_bytes, .. }) => {
                return LocalBuildOutcome::Failed {
                    cause: LocalFailureCause::Disk {
                        required_free_bytes: required_bytes,
                    },
                    reason: "insufficient free disk space before local dependency fetch".into(),
                };
            }
            Err(DiskHeadroomError::Unreadable(reason)) => {
                return LocalBuildOutcome::Failed {
                    cause: LocalFailureCause::Preflight,
                    reason,
                };
            }
        };
    if let Some(meter) = req.meter {
        let key = CallKey::new("cargo", "crates-io", CARGO_CALLER);
        meter.record_call(&key, "", true, meter.now());
    }
    let mut fetch_cmd = clean_test_env.command(&req.toolchain.cargo, &src_test);
    fetch_cmd.args([
        "fetch",
        "--locked",
        "--target",
        req.toolchain.host_triple.as_str(),
    ]);
    match run_monitored_command(
        &mut fetch_cmd,
        req.limit,
        Some(DiskWatch::new(&staging_root, fetch_starting_free)),
    ) {
        Ok(out) if out.status.success() => {}
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            if is_transient_cargo_network_error(&stderr) {
                return LocalBuildOutcome::TemporaryUnavailable(
                    "cargo dependency fetch temporarily unavailable".into(),
                );
            }
            return LocalBuildOutcome::Failed {
                cause: LocalFailureCause::Build,
                reason: format!("local cargo fetch failed with exit {:?}", out.status.code()),
            };
        }
        Err(MonitoredError::DiskExhausted { required_for_retry }) => {
            return LocalBuildOutcome::Failed {
                cause: LocalFailureCause::Disk {
                    required_free_bytes: required_for_retry,
                },
                reason: "local cargo fetch stopped to preserve disk headroom floor".into(),
            };
        }
        Err(MonitoredError::TimedOut) => {
            return LocalBuildOutcome::TemporaryUnavailable(
                "local cargo fetch exceeded the build time limit".into(),
            );
        }
        Err(MonitoredError::Io(reason)) => {
            return LocalBuildOutcome::Failed {
                cause: LocalFailureCause::Build,
                reason: format!("local cargo fetch failed to execute: {reason}"),
            };
        }
    }

    // 3. Offline workspace version discovery on pinned source.
    let workspace_version =
        match discover_workspace_version(req.toolchain, &src_test, &clean_test_env, req.limit) {
            Ok(ver) => ver,
            Err(reason) => {
                return LocalBuildOutcome::Failed {
                    cause: LocalFailureCause::Build,
                    reason,
                };
            }
        };
    let expected_identity = format!("{workspace_version}+local.{}", req.commit);
    match parse_build_identity(&expected_identity) {
        Ok(parsed) if parsed.core() >= req.active_core => {}
        Ok(_) => {
            return LocalBuildOutcome::Failed {
                cause: LocalFailureCause::Build,
                reason: "canonical main workspace version is below active SemVer core".into(),
            };
        }
        Err(err) => {
            return LocalBuildOutcome::Failed {
                cause: LocalFailureCause::Build,
                reason: format!("pinned workspace version is invalid: {err}"),
            };
        }
    }

    // 4. Offline host workspace test suite via `scripts/with-runtime-homes.py`.
    let launcher_script = src_test.join("scripts/with-runtime-homes.py");
    if !launcher_script.is_file() {
        return LocalBuildOutcome::Failed {
            cause: LocalFailureCause::Test,
            reason: "pinned canonical source is missing scripts/with-runtime-homes.py".into(),
        };
    }
    let test_starting_free =
        match check_volume_headroom(&staging_root, estimate_test_bytes(pkg_count)) {
            Ok(avail) => avail,
            Err(DiskHeadroomError::Insufficient { required_bytes, .. }) => {
                return LocalBuildOutcome::Failed {
                    cause: LocalFailureCause::Disk {
                        required_free_bytes: required_bytes,
                    },
                    reason: "insufficient free disk space before local workspace tests".into(),
                };
            }
            Err(DiskHeadroomError::Unreadable(reason)) => {
                return LocalBuildOutcome::Failed {
                    cause: LocalFailureCause::Preflight,
                    reason,
                };
            }
        };
    let mut test_cmd = clean_test_env.command(&req.toolchain.python3, &src_test);
    test_cmd
        .env("LANG", "C.UTF-8")
        .env("PYTHONUTF8", "1")
        .env("RUST_TEST_THREADS", jobs.to_string());
    if let Some(fence) = req.env.get("INSTRUKT_WRITE_FENCE") {
        test_cmd.env("INSTRUKT_WRITE_FENCE", fence);
    }
    test_cmd
        .arg("scripts/with-runtime-homes.py")
        .arg(&req.toolchain.cargo)
        .args(["test", "--locked", "--offline", "--workspace"]);
    match run_monitored_command(
        &mut test_cmd,
        req.limit,
        Some(DiskWatch::new(&staging_root, test_starting_free)),
    ) {
        Ok(out) if out.status.success() => {}
        Ok(out) => {
            return LocalBuildOutcome::Failed {
                cause: LocalFailureCause::Test,
                reason: format!(
                    "local host workspace tests failed (exit {:?}); active binary preserved",
                    out.status.code()
                ),
            };
        }
        Err(MonitoredError::DiskExhausted { required_for_retry }) => {
            return LocalBuildOutcome::Failed {
                cause: LocalFailureCause::Disk {
                    required_free_bytes: required_for_retry,
                },
                reason: "local host workspace tests stopped to preserve disk headroom floor".into(),
            };
        }
        Err(MonitoredError::TimedOut) => {
            return LocalBuildOutcome::Failed {
                cause: LocalFailureCause::Test,
                reason: "local host workspace tests exceeded the 3-hour time ceiling".into(),
            };
        }
        Err(MonitoredError::Io(reason)) => {
            return LocalBuildOutcome::Failed {
                cause: LocalFailureCause::Test,
                reason: format!("local host workspace tests failed to execute: {reason}"),
            };
        }
    }

    // 5. Reclaim test artifacts before assembling the release binary.
    let _ = fsx::remove_dir_all(&target_test);
    let _ = fsx::remove_dir_all(&src_test);

    // 6. Fresh clean detached source materialization #2 for release build.
    if let Err(reason) = repo.materialize_detached_checkout(req.commit, &src_build, req.limit) {
        return LocalBuildOutcome::Failed {
            cause: LocalFailureCause::Build,
            reason: format!("failed to rematerialize clean source for release build: {reason}"),
        };
    }

    // 7. Offline release build under explicit destination-dependent authority.
    let build_starting_free =
        match check_volume_headroom(&staging_root, estimate_release_bytes(pkg_count)) {
            Ok(avail) => avail,
            Err(DiskHeadroomError::Insufficient { required_bytes, .. }) => {
                return LocalBuildOutcome::Failed {
                    cause: LocalFailureCause::Disk {
                        required_free_bytes: required_bytes,
                    },
                    reason: "insufficient free disk space before local release build".into(),
                };
            }
            Err(DiskHeadroomError::Unreadable(reason)) => {
                return LocalBuildOutcome::Failed {
                    cause: LocalFailureCause::Preflight,
                    reason,
                };
            }
        };
    let clean_build_env = CleanEnv {
        target_dir: &target_release,
        ..clean_test_env
    };
    let mut build_cmd = clean_build_env.command(&req.toolchain.cargo, &src_build);
    build_cmd
        .env("INSTRUKT_LOCAL_SHA", req.commit.as_str())
        .args([
            "build",
            "--locked",
            "--offline",
            "--release",
            "--bin",
            "instrukt",
        ]);
    if req.destination.is_live() {
        let canonical_src = match std::fs::canonicalize(&src_build) {
            Ok(p) => p,
            Err(err) => {
                return LocalBuildOutcome::Failed {
                    cause: LocalFailureCause::Build,
                    reason: format!("failed to canonicalize clean build source root: {err}"),
                };
            }
        };
        build_cmd
            .env("INSTRUKT_RELEASE_BUILD", "local")
            .env("INSTRUKT_LOCAL_SOURCE_ROOT", canonical_src);
    }
    match run_monitored_command(
        &mut build_cmd,
        req.limit,
        Some(DiskWatch::new(&staging_root, build_starting_free)),
    ) {
        Ok(out) if out.status.success() => {}
        Ok(out) => {
            return LocalBuildOutcome::Failed {
                cause: LocalFailureCause::Build,
                reason: format!(
                    "local release compilation failed (exit {:?}); active binary preserved",
                    out.status.code()
                ),
            };
        }
        Err(MonitoredError::DiskExhausted { required_for_retry }) => {
            return LocalBuildOutcome::Failed {
                cause: LocalFailureCause::Disk {
                    required_free_bytes: required_for_retry,
                },
                reason: "local release compilation stopped to preserve disk headroom floor".into(),
            };
        }
        Err(MonitoredError::TimedOut) => {
            return LocalBuildOutcome::Failed {
                cause: LocalFailureCause::Build,
                reason: "local release compilation exceeded the 3-hour time ceiling".into(),
            };
        }
        Err(MonitoredError::Io(reason)) => {
            return LocalBuildOutcome::Failed {
                cause: LocalFailureCause::Build,
                reason: format!("local release compilation failed to execute: {reason}"),
            };
        }
    }

    let binary_path = target_release.join("release/instrukt");
    let meta = match std::fs::symlink_metadata(&binary_path) {
        Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => meta,
        Ok(_) => {
            return LocalBuildOutcome::Failed {
                cause: LocalFailureCause::Build,
                reason: "compiled local binary is not a regular file".into(),
            };
        }
        Err(err) => {
            return LocalBuildOutcome::Failed {
                cause: LocalFailureCause::Build,
                reason: format!("compiled local binary is missing: {err}"),
            };
        }
    };
    let binary_size = meta.len();

    // Check destination volume separately before handing off to swap.
    match check_volume_headroom(req.destination.path(), binary_size.saturating_mul(2)) {
        Ok(_) => {}
        Err(DiskHeadroomError::Insufficient { required_bytes, .. }) => {
            return LocalBuildOutcome::Failed {
                cause: LocalFailureCause::Disk {
                    required_free_bytes: required_bytes,
                },
                reason: "insufficient free disk space on destination volume for binary swap".into(),
            };
        }
        Err(DiskHeadroomError::Unreadable(reason)) => {
            return LocalBuildOutcome::Failed {
                cause: LocalFailureCause::Preflight,
                reason,
            };
        }
    }

    LocalBuildOutcome::Ready(Box::new(StagedLocalArtifact {
        binary_path,
        binary_size,
        expected_identity,
        _staging: staging,
    }))
}

fn local_parallelism() -> usize {
    std::thread::available_parallelism()
        .map_or(1, usize::from)
        .clamp(1, MAX_LOCAL_PARALLELISM)
}

fn populate_tools_bin(tools_bin: &Path, tc: &HostToolchain) -> Result<(), String> {
    for (name, target) in [
        ("nats-server", &tc.nats_server),
        ("git", &tc.git),
        ("python3", &tc.python3),
        ("cargo", &tc.cargo),
        ("rustc", &tc.rustc),
        ("rustdoc", &tc.rustdoc),
        ("cc", &tc.linker),
    ] {
        let link = tools_bin.join(name);
        fsx::symlink(target, &link)
            .map_err(|err| format!("failed to stage tool symlink `{name}`: {err}"))?;
    }
    Ok(())
}

struct CleanEnv<'a> {
    env: &'a Env,
    path_env: &'a str,
    cargo_home: &'a Path,
    target_dir: &'a Path,
    tmp_dir: &'a Path,
    jobs: usize,
}

impl CleanEnv<'_> {
    fn command(&self, program: &Path, cwd: &Path) -> Command {
        let mut cmd = Command::new(program);
        cmd.current_dir(cwd)
            .env_clear()
            .env("PATH", self.path_env)
            .env("CARGO_HOME", self.cargo_home)
            .env("CARGO_TARGET_DIR", self.target_dir)
            .env("CARGO_BUILD_JOBS", self.jobs.to_string())
            .env("TMPDIR", self.tmp_dir)
            .env("LC_ALL", "C");
        for key in ["HOME", "USER", "LOGNAME", "RUSTUP_HOME"] {
            if let Some(val) = self.env.get(key) {
                cmd.env(key, val);
            }
        }
        cmd
    }
}

#[derive(Debug, Deserialize)]
struct CargoMetadata {
    packages: Vec<CargoPackage>,
}

#[derive(Debug, Deserialize)]
struct CargoPackage {
    name: String,
    version: String,
    #[serde(default)]
    targets: Vec<CargoTarget>,
}

#[derive(Debug, Deserialize)]
struct CargoTarget {
    name: String,
    #[serde(default)]
    kind: Vec<String>,
}

fn discover_workspace_version(
    tc: &HostToolchain,
    src_dir: &Path,
    clean: &CleanEnv<'_>,
    limit: Limit,
) -> Result<String, String> {
    let mut cmd = clean.command(&tc.cargo, src_dir);
    cmd.args([
        "metadata",
        "--locked",
        "--offline",
        "--no-deps",
        "--format-version",
        "1",
    ]);
    let out = run_monitored_command(&mut cmd, limit, None)
        .map_err(|err| format!("cargo metadata failed: {err:?}"))?;
    if !out.status.success() {
        return Err(format!(
            "offline cargo metadata failed (exit {:?})",
            out.status.code()
        ));
    }
    let meta: CargoMetadata = serde_json::from_slice(&out.stdout)
        .map_err(|err| format!("malformed cargo metadata JSON: {err}"))?;
    let pkg = meta
        .packages
        .iter()
        .find(|p| {
            p.targets
                .iter()
                .any(|t| t.name == "instrukt" && t.kind.iter().any(|k| k == "bin"))
        })
        .or_else(|| meta.packages.iter().find(|p| p.name == "instrukt"))
        .or_else(|| (meta.packages.len() == 1).then(|| &meta.packages[0]))
        .ok_or_else(|| "cargo metadata contained no `instrukt` binary package".to_owned())?;
    Ok(pkg.version.clone())
}

fn is_transient_cargo_network_error(stderr: &str) -> bool {
    if crate::sources::classify_git_remote_stderr(stderr).is_some() {
        return true;
    }
    let lower = stderr.to_ascii_lowercase();
    lower.contains("failed to get `")
        && (lower.contains("timed out")
            || lower.contains("could not resolve")
            || lower.contains("connection refused")
            || lower.contains("connection reset")
            || lower.contains("status 5")
            || lower.contains("status 429"))
}

struct DiskWatch {
    volume_path: PathBuf,
    starting_free: u64,
    floor_plus_margin: u64,
}

impl DiskWatch {
    fn new(volume_path: &Path, starting_free: u64) -> Self {
        Self {
            volume_path: volume_path.to_path_buf(),
            starting_free,
            floor_plus_margin: HEADROOM_FLOOR_BYTES.saturating_add(SAFETY_MARGIN_BYTES),
        }
    }
}

#[derive(Debug)]
struct MonitoredOutput {
    status: ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

#[derive(Debug)]
enum MonitoredError {
    TimedOut,
    DiskExhausted { required_for_retry: u64 },
    Io(String),
}

fn run_monitored_command(
    cmd: &mut Command,
    limit: Limit,
    disk_watch: Option<DiskWatch>,
) -> Result<MonitoredOutput, MonitoredError> {
    if limit.remaining().is_zero() {
        return Err(MonitoredError::TimedOut);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let (mut child, group) = spawn(cmd).map_err(|err| MonitoredError::Io(err.to_string()))?;
    let stdout_rx = spawn_bounded_reader(child.stdout.take(), MAX_CAPTURED_OUTPUT_BYTES)?;
    let stderr_rx = spawn_bounded_reader(child.stderr.take(), MAX_CAPTURED_OUTPUT_BYTES)?;

    let mut last_disk_check = Instant::now();
    let status = loop {
        match group.try_wait(&mut child) {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(err) => {
                let _ = group.stop();
                let _ = group.wait(&mut child);
                return Err(MonitoredError::Io(err.to_string()));
            }
        }
        if limit.remaining().is_zero() {
            let _ = group.stop();
            let _ = group.wait(&mut child);
            return Err(MonitoredError::TimedOut);
        }
        if let Some(ref watch) = disk_watch
            && last_disk_check.elapsed() >= DISK_POLL_INTERVAL
        {
            last_disk_check = Instant::now();
            if let Ok(avail) = available_bytes_for(&watch.volume_path)
                && avail < watch.floor_plus_margin
            {
                let _ = group.stop();
                let _ = group.wait(&mut child);
                return Err(MonitoredError::DiskExhausted {
                    required_for_retry: retry_required_after_exhaustion(watch.starting_free),
                });
            }
        }
        std::thread::sleep(MONITOR_POLL_INTERVAL.min(limit.remaining()));
    };

    let _ = group.stop();
    let drain_budget = Duration::from_secs(5);
    let stdout = stdout_rx.recv_timeout(drain_budget).unwrap_or_default();
    let stderr = stderr_rx.recv_timeout(drain_budget).unwrap_or_default();
    Ok(MonitoredOutput {
        status,
        stdout,
        stderr,
    })
}

fn spawn_bounded_reader<R: Read + Send + 'static>(
    pipe: Option<R>,
    max_bytes: usize,
) -> Result<mpsc::Receiver<Vec<u8>>, MonitoredError> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("instrukt-local-build-drain".into())
        .spawn(move || {
            let mut ring = Vec::new();
            if let Some(mut reader) = pipe {
                let mut buf = [0u8; 8192];
                while let Ok(n) = reader.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    ring.extend_from_slice(&buf[..n]);
                    if ring.len() > max_bytes {
                        let excess = ring.len() - max_bytes;
                        ring.drain(0..excess);
                    }
                }
            }
            let _ = tx.send(ring);
        })
        .map_err(|err| MonitoredError::Io(err.to_string()))?;
    Ok(rx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitored_command_stops_and_reaps_process_group_on_timeout() {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "sleep 30 & wait"]);
        let limit = Limit::start(Duration::from_millis(150));
        let started = Instant::now();
        let err = run_monitored_command(&mut cmd, limit, None).unwrap_err();
        assert!(matches!(err, MonitoredError::TimedOut));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn reap_abandoned_staging_removes_only_matching_home_local_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.state_dir()).unwrap();
        let abandoned = home.state_dir().join(format!("{STAGING_PREFIX}old"));
        let unrelated = home.state_dir().join("keep-me");
        std::fs::create_dir_all(&abandoned).unwrap();
        std::fs::write(abandoned.join("file"), b"x").unwrap();
        std::fs::create_dir_all(&unrelated).unwrap();

        reap_abandoned_staging(&home);

        assert!(!abandoned.exists());
        assert!(unrelated.exists());
    }
}
