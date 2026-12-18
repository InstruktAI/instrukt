//! Supervised host verification and release compilation of a pinned canonical
//! `main` revision (`project/instrukt/spec/domain/runner`, Host verification
//! and Build authority).
//!
//! External `python3` and `cargo` executables are required here because host
//! verification runs the repository's isolated test launcher
//! (`scripts/with-runtime-homes.py`) and compiles the pinned Rust workspace
//! with locked dependencies and the host's installed toolchain.

use std::io::Read;
use std::num::NonZeroU64;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use instrukt_core::config::{Admitted, Env};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::process::{Limit, spawn};
use instrukt_outside::{CallKey, CallMeter};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest as _, Sha256};

use super::_admit::parse_build_identity;
use super::_checkout::PrivateCanonicalRepo;
use super::_host::{
    DISK_POLL_INTERVAL, DiskHeadroomError, HostToolchain, SAFETY_MARGIN_BYTES, available_bytes_for,
    check_volume_headroom, count_lockfile_packages, estimate_fetch_bytes, estimate_release_bytes,
    estimate_test_bytes, retry_required_after_exhaustion, verify_pinned_toolchain,
};
use super::_install::InstallDestination;
use super::_state::{LocalFailureCause, Sha1Commit};
use crate::backup::HEADROOM_FLOOR_BYTES;

/// Monotonic wall-clock ceiling spanning local acquisition, verification,
/// release compilation, and final revalidation.
pub(crate) const LOCAL_BUILD_LIMIT: Duration = Duration::from_secs(3 * 60 * 60);

/// Caller identifier recorded on `CallMeter` for online Cargo dependency fetches.
pub(crate) const CARGO_CALLER: &str = "runner.self_update.cargo";

/// Private scratch directory prefix outside live home, install directory, and
/// developer checkouts.
pub(crate) const STAGING_PREFIX: &str = "instrukt-self-update-local-";

/// Legacy in-home staging prefix reaped during cleanup after upgrade.
const LEGACY_STATE_STAGING_PREFIX: &str = ".self-update-staging-local-";

/// Maximum tail bytes retained from child stdout/stderr streams so verbose
/// build or test logs stay bounded in memory.
const MAX_CAPTURED_OUTPUT_BYTES: usize = 64 * 1024;

/// Poll cadence while supervising an active child process group.
const MONITOR_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Maximum parallelism granted to host Cargo builds and test runs.
const MAX_LOCAL_PARALLELISM: usize = 4;

fn canonical_or_raw(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn home_staging_prefix(home: &Home) -> String {
    let canonical = canonical_or_raw(home.root());
    let digest = Sha256::digest(canonical.as_os_str().as_encoded_bytes());
    let hex = hex::encode(digest);
    format!("{STAGING_PREFIX}{}-", &hex[..16])
}

fn find_ancestor_cargo_config(dir: &Path) -> Option<PathBuf> {
    for ancestor in dir.ancestors() {
        let cargo_dir = ancestor.join(".cargo");
        if cargo_dir.join("config.toml").exists() || cargo_dir.join("config").exists() {
            return Some(cargo_dir);
        }
    }
    None
}

fn resolve_candidate_temp_parent(env: &Env) -> Result<PathBuf, String> {
    let raw = match env.get("TMPDIR").map(str::trim).filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => std::env::temp_dir(),
    };
    if !raw.is_dir() {
        return Err(format!(
            "temporary scratch parent `{}` is not an existing directory",
            raw.display()
        ));
    }
    std::fs::canonicalize(&raw).map_err(|err| {
        format!(
            "failed to canonicalize temporary scratch parent `{}`: {err}",
            raw.display()
        )
    })
}

/// Resolves and validates the parent directory for private local build staging,
/// ensuring it sits outside the live home, installation directory, and adopted
/// checkouts and has no ancestor `.cargo/config(.toml)` file.
pub(crate) fn resolve_staging_parent(
    home: &Home,
    env: &Env,
    destination: &InstallDestination,
    admitted: &Admitted,
) -> Result<PathBuf, String> {
    let parent = resolve_candidate_temp_parent(env)?;
    let mut excluded = vec![canonical_or_raw(home.root())];
    if let Some(dest_parent) = destination.path().parent() {
        excluded.push(canonical_or_raw(dest_parent));
    }
    for project in admitted.projects() {
        excluded.push(canonical_or_raw(&project.checkout));
    }
    if excluded.iter().any(|root| parent.starts_with(root)) {
        return Err(
            "local build scratch parent must lie outside the home, install directory, and adopted checkouts"
                .into(),
        );
    }
    if find_ancestor_cargo_config(&parent).is_some() {
        return Err(
            "refusing local build scratch parent under an ancestor `.cargo` configuration".into(),
        );
    }
    Ok(parent)
}

/// RAII staging guard ensuring private owner-only (`0700`) local build
/// directories outside the home, install directory, and checkouts are removed
/// on every exit path.
pub(crate) struct LocalStagingGuard {
    dir: tempfile::TempDir,
}

impl LocalStagingGuard {
    pub(crate) fn new(
        home: &Home,
        env: &Env,
        destination: &InstallDestination,
        admitted: &Admitted,
    ) -> Result<Self, String> {
        let parent = resolve_staging_parent(home, env, destination, admitted)?;
        let prefix = home_staging_prefix(home);
        let dir = fsx::temp_dir_in(tempfile::Builder::new().prefix(&prefix), &parent)
            .map_err(|err| format!("failed to create private local staging directory: {err}"))?;
        fsx::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))
            .map_err(|err| format!("failed to restrict local staging permissions: {err}"))?;
        if find_ancestor_cargo_config(dir.path()).is_some() {
            return Err(
                "refusing local build staging directory under an ancestor `.cargo` configuration"
                    .into(),
            );
        }
        Ok(Self { dir })
    }

    pub(crate) fn path(&self) -> &Path {
        self.dir.path()
    }
}

/// Reaps demonstrably abandoned private local-build staging directories for
/// `home` while `state/self-update.lock` is held. Only removes directories
/// matching this home's unique staging prefix under the scratch parent (plus
/// any legacy in-state staging directories left by an earlier release).
pub(crate) fn reap_abandoned_staging(home: &Home, env: &Env) {
    if let Ok(parent) = resolve_candidate_temp_parent(env) {
        reap_prefix_in(&parent, &home_staging_prefix(home));
    }
    reap_prefix_in(&home.state_dir(), LEGACY_STATE_STAGING_PREFIX);
}

fn reap_prefix_in(parent: &Path, prefix: &str) {
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.starts_with(prefix) {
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
    pub commit: &'a Sha1Commit,
    pub active_core: &'a Version,
    pub toolchain: &'a HostToolchain,
    pub destination: &'a InstallDestination,
    pub env: &'a Env,
    pub meter: Option<&'a CallMeter>,
    pub limit: Limit,
}

/// Executes the complete pinned local verification and build pipeline:
/// 1. Clean detached materialization #1 (`src-test`).
/// 2. Verify pinned host Rust toolchain from `src-test` with auto-install disabled.
/// 3. Single online `cargo fetch --locked --target <host-triple>` into a fresh
///    private `CARGO_HOME`.
/// 4. Offline `cargo metadata` version discovery + SemVer core floor check.
/// 5. Offline `scripts/with-runtime-homes.py cargo test --locked --offline --workspace`
///    under development identity with periodic disk headroom monitoring
///    ([`DISK_POLL_INTERVAL`]).
/// 6. Reclamation of test target directory.
/// 7. Fresh clean detached materialization #2 (`src-build`).
/// 8. Offline `cargo build --locked --offline --release --bin instrukt` with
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
    let build_tmp = staging_root.join("tmp");
    let src_test = staging_root.join("src-test");
    let src_build = staging_root.join("src-build");

    for dir in [
        &cargo_home,
        &target_test,
        &target_release,
        &tools_bin,
        &build_tmp,
    ] {
        if let Err(err) = fsx::create_dir_all(dir) {
            return LocalBuildOutcome::Failed {
                cause: LocalFailureCause::Build,
                reason: format!("failed to prepare private local build directory: {err}"),
            };
        }
        if let Err(err) = fsx::set_permissions(dir, std::fs::Permissions::from_mode(0o700)) {
            return LocalBuildOutcome::Failed {
                cause: LocalFailureCause::Build,
                reason: format!("failed to restrict private local build directory: {err}"),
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
        tmp_dir: &build_tmp,
        jobs,
    };

    // 1. Materialize clean detached source #1 for dependency fetch and tests.
    if let Err(reason) = repo.materialize_detached_checkout(req.commit, &src_test, req.limit) {
        return LocalBuildOutcome::Failed {
            cause: LocalFailureCause::Build,
            reason: format!("failed to materialize pinned canonical source: {reason}"),
        };
    }

    // 2. Verify the pinned toolchain selected by `src-test` is already installed
    //    (with `RUSTUP_AUTO_INSTALL=0`) before any dependency fetch or build.
    let pinned_host_triple =
        match verify_pinned_toolchain(req.toolchain, req.env, &src_test, &cargo_home, &build_tmp) {
            Ok(triple) => triple,
            Err(reason) => {
                return LocalBuildOutcome::Failed {
                    cause: LocalFailureCause::Preflight,
                    reason,
                };
            }
        };

    let pkg_count = match count_lockfile_packages(&src_test) {
        Ok(count) => count,
        Err(reason) => {
            return LocalBuildOutcome::Failed {
                cause: LocalFailureCause::Preflight,
                reason,
            };
        }
    };

    // 3. Single online `cargo fetch --locked --target <host-triple>`.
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
    fetch_cmd.args(["fetch", "--locked", "--target", pinned_host_triple.as_str()]);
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
        Err(MonitoredError::DiskUnreadable(reason)) => {
            return LocalBuildOutcome::Failed {
                cause: LocalFailureCause::Preflight,
                reason,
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
    let mut test_cmd = clean_test_env.test_command(&req.toolchain.python3, &src_test);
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
        Err(MonitoredError::DiskUnreadable(reason)) => {
            return LocalBuildOutcome::Failed {
                cause: LocalFailureCause::Preflight,
                reason,
            };
        }
        Err(MonitoredError::TimedOut) => {
            return LocalBuildOutcome::Failed {
                cause: LocalFailureCause::Test,
                reason: "local host workspace tests exceeded the local build time limit".into(),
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
    for path in [&target_test, &src_test] {
        if let Err(err) = fsx::remove_dir_all(path) {
            return LocalBuildOutcome::Failed {
                cause: LocalFailureCause::Build,
                reason: format!(
                    "failed to reclaim local test artifacts before release build: {err}"
                ),
            };
        }
    }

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
        Err(MonitoredError::DiskUnreadable(reason)) => {
            return LocalBuildOutcome::Failed {
                cause: LocalFailureCause::Preflight,
                reason,
            };
        }
        Err(MonitoredError::TimedOut) => {
            return LocalBuildOutcome::Failed {
                cause: LocalFailureCause::Build,
                reason: "local release compilation exceeded the local build time limit".into(),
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
            .env("RUSTUP_AUTO_INSTALL", "0")
            .env("TMPDIR", self.tmp_dir)
            .env("LC_ALL", "C");
        for key in ["HOME", "USER", "LOGNAME", "RUSTUP_HOME"] {
            if let Some(val) = self.env.get(key) {
                cmd.env(key, val);
            }
        }
        cmd
    }

    /// Host test-check environment (`project/instrukt/policy/testing`): inherits
    /// `HOME`, broad XDG base directories, and `TMPDIR` unchanged while isolating
    /// build state through narrow application-root variables.
    fn test_command(&self, program: &Path, cwd: &Path) -> Command {
        let mut cmd = Command::new(program);
        cmd.current_dir(cwd)
            .env_clear()
            .env("PATH", self.path_env)
            .env("CARGO_HOME", self.cargo_home)
            .env("CARGO_TARGET_DIR", self.target_dir)
            .env("CARGO_BUILD_JOBS", self.jobs.to_string())
            .env("RUSTUP_AUTO_INSTALL", "0")
            .env("LANG", "C.UTF-8")
            .env("PYTHONUTF8", "1")
            .env("RUST_TEST_THREADS", self.jobs.to_string());
        for key in [
            "HOME",
            "USER",
            "LOGNAME",
            "RUSTUP_HOME",
            "TMPDIR",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_CACHE_HOME",
            "XDG_STATE_HOME",
            "XDG_RUNTIME_DIR",
            "INSTRUKT_WRITE_FENCE",
        ] {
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
        .ok_or_else(|| "cargo metadata contained no `instrukt` binary target".to_owned())?;
    Ok(pkg.version.clone())
}

fn has_transient_http_status(lower: &str) -> bool {
    const MARKERS: [&str; 12] = [
        "got 429",
        "got 500",
        "got 502",
        "got 503",
        "got 504",
        "status 429",
        "status 5",
        "http 429",
        "http 5",
        "too many requests",
        "service unavailable",
        "gateway timeout",
    ];
    if MARKERS.iter().any(|marker| lower.contains(marker)) {
        return true;
    }
    // Match any 5xx code in Cargo's `got 5xx` wording.
    lower.match_indices("got 5").any(|(idx, _)| {
        let tail = &lower.as_bytes()[idx + 4..];
        tail.len() >= 3 && tail[0] == b'5' && tail[1].is_ascii_digit() && tail[2].is_ascii_digit()
    })
}

fn is_transient_cargo_network_error(stderr: &str) -> bool {
    if crate::sources::classify_git_remote_stderr(stderr).is_some() {
        return true;
    }
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("spurious network error") {
        return true;
    }
    let has_http_or_download_context = lower.contains("failed to get successful http response")
        || lower.contains("failed to download from")
        || lower.contains("failed to get `")
        || lower.contains("error sending request")
        || lower.contains("could not connect to server");
    if !has_http_or_download_context {
        return false;
    }
    has_transient_http_status(&lower)
        || [
            "timed out",
            "timeout",
            "could not resolve",
            "failed to resolve",
            "temporary failure in name resolution",
            "connection refused",
            "connection reset",
            "connection closed",
            "broken pipe",
            "unexpected eof",
            "network is unreachable",
            "ssl",
            "tls",
            "bad gateway",
        ]
        .iter()
        .any(|symptom| lower.contains(symptom))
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
    DiskExhausted { required_for_retry: NonZeroU64 },
    DiskUnreadable(String),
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
            match available_bytes_for(&watch.volume_path) {
                Ok(avail) if avail < watch.floor_plus_margin => {
                    let _ = group.stop();
                    let _ = group.wait(&mut child);
                    return Err(MonitoredError::DiskExhausted {
                        required_for_retry: retry_required_after_exhaustion(watch.starting_free),
                    });
                }
                Ok(_) => {}
                Err(err) => {
                    let _ = group.stop();
                    let _ = group.wait(&mut child);
                    return Err(MonitoredError::DiskUnreadable(err));
                }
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
    fn cargo_network_classifier_recognizes_http_503_got_wording() {
        assert!(is_transient_cargo_network_error(
            "error: failed to get successful HTTP response from `https://index.crates.io/config.json`, got 503"
        ));
    }

    #[test]
    fn cargo_network_classifier_recognizes_http_429_rate_limit() {
        assert!(is_transient_cargo_network_error(
            "error: failed to get successful HTTP response from `https://static.crates.io/crates/serde/serde-1.0.crate`, got 429"
        ));
    }

    #[test]
    fn cargo_network_classifier_recognizes_download_timeout() {
        assert!(is_transient_cargo_network_error(
            "error: failed to download from `https://static.crates.io/crates/foo/foo-1.0.crate`\nCaused by:\n  operation timed out"
        ));
    }

    #[test]
    fn cargo_network_classifier_rejects_404_and_lockfile_defects() {
        assert!(!is_transient_cargo_network_error(
            "error: failed to get successful HTTP response from `https://static.crates.io/crates/missing`, got 404"
        ));
        assert!(!is_transient_cargo_network_error(
            "error: the lock file Cargo.lock needs to be updated but --locked was passed"
        ));
    }

    #[test]
    fn ancestor_cargo_config_detector_flags_parent_dot_cargo_config_toml() {
        let dir = tempfile::tempdir().unwrap();
        let cargo_dir = dir.path().join(".cargo");
        std::fs::create_dir_all(&cargo_dir).unwrap();
        std::fs::write(cargo_dir.join("config.toml"), "[build]\n").unwrap();
        let nested = dir.path().join("sub/work");
        std::fs::create_dir_all(&nested).unwrap();
        assert_eq!(find_ancestor_cargo_config(&nested), Some(cargo_dir));
    }

    #[test]
    fn reap_abandoned_staging_removes_only_matching_home_local_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().join("user"));
        let scratch = dir.path().join("scratch");
        std::fs::create_dir_all(home.state_dir()).unwrap();
        std::fs::create_dir_all(&scratch).unwrap();
        let env = Env::from_pairs([("TMPDIR", scratch.to_string_lossy().as_ref())]);

        let abandoned = scratch.join(format!("{}old", home_staging_prefix(&home)));
        let legacy = home
            .state_dir()
            .join(format!("{LEGACY_STATE_STAGING_PREFIX}old"));
        let other_home = scratch.join(format!("{STAGING_PREFIX}ffffffffffffffff-keep"));
        let unrelated = scratch.join("keep-me");
        for p in [&abandoned, &legacy, &other_home, &unrelated] {
            std::fs::create_dir_all(p).unwrap();
        }

        reap_abandoned_staging(&home, &env);

        assert!(!abandoned.exists());
        assert!(!legacy.exists());
        assert!(other_home.exists());
        assert!(unrelated.exists());
    }
}
