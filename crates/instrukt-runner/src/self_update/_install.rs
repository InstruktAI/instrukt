//! Native verified binary installation, atomic replacement, convergence
//! invocation, and deterministic local post-install health assessment
//! (`project/instrukt/spec/feature/runner/self-update`).

use std::io::Write as _;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use instrukt_core::BuildIdentity;
use instrukt_core::config::{Configuration, Env, ReleaseChannel};
use instrukt_core::fsx;
use instrukt_core::home::{HOME_DIR_NAME, Home, Opening};
use instrukt_core::process::{Invocation, Limit};
use instrukt_outside::http::{
    ClientConfig, build_client, read_bounded_body, redact_url, send_metered,
};
use instrukt_outside::{CallKey, CallMeter, ChargeRule};
use sha2::{Digest as _, Sha256};

use super::_admit::{host_target_triple, parse_checksum_for_target};
use super::_poll::{MAX_CHECKSUMS_BYTES, check_download_url};
use super::_signing::{
    SigningOutcome, SigningStorePaths, SigningTools, sign_and_verify_staged_binary,
};
use super::InstallTarget;

/// Maximum release archive size accepted by self-update.
const MAX_ARCHIVE_BYTES: usize = 128 * 1024 * 1024;

/// HTTP timeout for downloading a release archive.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);

/// Timeout for running writing `instrukt install` (accommodates first-time
/// macOS local speech-to-text Homebrew install + 574 MB model download + start
/// wait with margin).
const INSTALL_TIMEOUT: Duration = Duration::from_secs(1_500);

/// Timeout for running read-only `instrukt install --check`.
const CHECK_TIMEOUT: Duration = Duration::from_secs(300);

/// Timeout for checking `<binary> --version`.
const VERSION_TIMEOUT: Duration = Duration::from_secs(15);

/// Typed installation destination carrying deployment-authority classification
/// (`project/instrukt/policy/deployment-authority`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum InstallDestination {
    /// Installed release-class binary operating on the real live home
    /// (`~/.instrukt`). Only this class may request `INSTRUKT_RELEASE_BUILD=local`.
    Live { path: PathBuf },
    /// Explicitly isolated absolute directory outside live home, default bin,
    /// and `XDG_BIN_HOME`, paired with a non-live home. Never requests live
    /// release build authority.
    Isolated { path: PathBuf },
}

impl InstallDestination {
    pub(crate) fn path(&self) -> &Path {
        match self {
            Self::Live { path } | Self::Isolated { path } => path.as_path(),
        }
    }

    pub(crate) fn is_live(&self) -> bool {
        matches!(self, Self::Live { .. })
    }

    /// Revalidates that `self` is still admitted with the exact same class and
    /// canonical target path and that neither the target nor its parent became
    /// a symlink or directory.
    pub(crate) fn revalidate(&self, home: &Home, env: &Env) -> Result<(), String> {
        let current = resolve_install_destination(home, env)?
            .ok_or_else(|| "self-update destination is no longer admitted".to_owned())?;
        if current.is_live() != self.is_live()
            || canonical_location(current.path()) != canonical_location(self.path())
        {
            return Err("self-update destination changed during pass".into());
        }
        verify_target_path(self.path())
    }

    /// Reads the active binary's identity for admission. For isolated `edge`
    /// destinations, queries the present target binary's exact `--version` and
    /// falls back to the running version only when the target is absent.
    /// Live destinations and `stable` keep the running compiled version.
    pub(crate) fn active_release_for_admission(
        &self,
        channel: ReleaseChannel,
    ) -> Result<String, String> {
        if self.is_live() || channel != ReleaseChannel::Edge {
            return Ok(instrukt_core::BUILD_VERSION.to_owned());
        }
        let target = self.path();
        match std::fs::symlink_metadata(target) {
            Ok(meta) if meta.file_type().is_symlink() => Err(format!(
                "refusing to read symbolic link target {}",
                target.display()
            )),
            Ok(meta) if !meta.is_file() => Err(format!(
                "install target {} is not a regular file",
                target.display()
            )),
            Ok(_) => read_binary_version(target),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                Ok(instrukt_core::BUILD_VERSION.to_owned())
            }
            Err(err) => Err(format!(
                "cannot inspect install target {}: {err}",
                target.display()
            )),
        }
    }
}

/// Snapshot of the target file's identity at pass entry so a stale process
/// detects if another writer replaced the binary underneath it before swap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetSnapshot {
    Absent,
    Present { dev: u64, ino: u64, size: u64 },
}

impl TargetSnapshot {
    pub fn capture(target: &Path) -> Result<Self, String> {
        match std::fs::symlink_metadata(target) {
            Ok(meta) if meta.file_type().is_symlink() => Err(format!(
                "refusing to replace symbolic link target {}",
                target.display()
            )),
            Ok(meta) if !meta.is_file() => Err(format!(
                "refusing to replace non-regular target {}",
                target.display()
            )),
            Ok(meta) => Ok(Self::Present {
                dev: meta.dev(),
                ino: meta.ino(),
                size: meta.len(),
            }),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::Absent),
            Err(err) => Err(format!(
                "cannot inspect install target {}: {err}",
                target.display()
            )),
        }
    }
}

/// Resolves and classifies the target binary destination for self-update,
/// enforcing deployment-authority guards for both live and isolated homes
/// (including unmarked isolated roots where `home.is_development()` is false).
pub(crate) fn resolve_install_destination(
    home: &Home,
    env: &Env,
) -> Result<Option<InstallDestination>, String> {
    resolve_install_destination_with(
        instrukt_core::BUILD,
        home.root(),
        home.machine_user_home(),
        home.is_development(),
        env,
        || {
            std::env::current_exe()
                .and_then(std::fs::canonicalize)
                .map_err(|err| format!("cannot locate active instrukt executable: {err}"))
        },
    )
}

fn resolve_install_destination_with(
    build: BuildIdentity,
    home_root: &Path,
    machine_user_home: &Path,
    is_dev_home: bool,
    env: &Env,
    current_exe: impl FnOnce() -> Result<PathBuf, String>,
) -> Result<Option<InstallDestination>, String> {
    let is_dev_build = build == BuildIdentity::Development;
    let is_live_home = targets_live_home_paths(home_root, machine_user_home);
    let is_dev = is_dev_build || is_dev_home;
    let xdg_bin = env
        .get("XDG_BIN_HOME")
        .filter(|s| !s.is_empty())
        .map(Path::new);

    if is_dev && is_live_home {
        return Ok(None);
    }

    if let Some(raw_dir) = env
        .get("INSTRUKT_INSTALL_DIR")
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let dir = PathBuf::from(raw_dir);
        if !is_live_home {
            // Non-live home (whether marked development or unmarked isolated):
            // always requires an explicitly isolated absolute directory outside
            // live home, default bin, and XDG_BIN_HOME, and never receives Live authority.
            if !is_allowed_dev_install_dir(&dir, machine_user_home, xdg_bin) {
                return if is_dev {
                    Ok(None)
                } else {
                    Err(format!(
                        "refusing non-isolated INSTRUKT_INSTALL_DIR `{raw_dir}` for non-live home"
                    ))
                };
            }
            let target = dir.join("instrukt");
            verify_target_path(&target)?;
            return Ok(Some(InstallDestination::Isolated { path: target }));
        }
        // Release build on the real live home with explicit INSTRUKT_INSTALL_DIR.
        if !dir.is_absolute() {
            return Err(format!(
                "INSTRUKT_INSTALL_DIR must be an absolute path (got `{raw_dir}`)"
            ));
        }
        let target = dir.join("instrukt");
        verify_target_path(&target)?;
        let exe = current_exe()?;
        if canonical_location(&target) == canonical_location(&exe) {
            return Ok(Some(InstallDestination::Live { path: target }));
        }
        return Err(format!(
            "refusing INSTRUKT_INSTALL_DIR `{raw_dir}` on live home; live self-update replaces only the running executable"
        ));
    }

    if is_dev || !is_live_home {
        return Ok(None);
    }

    let canonical = current_exe()?;
    verify_target_path(&canonical)?;
    Ok(Some(InstallDestination::Live { path: canonical }))
}

fn targets_live_home_paths(home_root: &Path, machine_user_home: &Path) -> bool {
    let live = machine_user_home.join(HOME_DIR_NAME);
    canonical_location(home_root) == canonical_location(&live)
}

/// Whether `install_dir` is an explicitly isolated absolute directory strictly
/// outside `$HOME/.local/bin`, `$XDG_BIN_HOME`, and `$HOME/.instrukt`.
pub(crate) fn is_allowed_dev_install_dir(
    install_dir: &Path,
    machine_user_home: &Path,
    xdg_bin_home: Option<&Path>,
) -> bool {
    if !install_dir.is_absolute() {
        return false;
    }
    let resolved_dir = canonical_location(install_dir);
    let mut forbidden = vec![
        canonical_location(&machine_user_home.join(".local").join("bin")),
        canonical_location(&machine_user_home.join(HOME_DIR_NAME)),
    ];
    if let Some(xdg) = xdg_bin_home
        && xdg.is_absolute()
    {
        forbidden.push(canonical_location(xdg));
    }
    !forbidden.iter().any(|root| resolved_dir.starts_with(root))
}

fn canonical_location(path: &Path) -> PathBuf {
    match path.canonicalize() {
        Ok(path) => path,
        Err(_) => match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) => canonical_location(parent).join(name),
            _ => path.to_path_buf(),
        },
    }
}

/// Refuses symlink or directory targets (or symlinked parent directories)
/// before reading, writing, or replacing the binary.
fn verify_target_path(target: &Path) -> Result<(), String> {
    if let Some(parent) = target.parent()
        && let Ok(meta) = std::fs::symlink_metadata(parent)
        && meta.file_type().is_symlink()
    {
        return Err(format!(
            "refusing to install into symlinked directory {}",
            parent.display()
        ));
    }
    match std::fs::symlink_metadata(target) {
        Ok(meta) if meta.file_type().is_symlink() => Err(format!(
            "refusing to replace symbolic link target {}",
            target.display()
        )),
        Ok(meta) if meta.is_dir() => Err(format!(
            "refusing to replace directory target {}",
            target.display()
        )),
        Ok(meta) if !meta.is_file() => Err(format!(
            "refusing to replace non-regular target {}",
            target.display()
        )),
        Ok(_) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!(
            "cannot inspect install target {}: {err}",
            target.display()
        )),
    }
}

/// Parses `"instrukt <version>"` output from `<binary> --version`.
pub(crate) fn parse_reported_version(stdout: &str) -> Option<&str> {
    let line = stdout.lines().next()?.trim();
    let version = line.strip_prefix("instrukt ")?.trim();
    (!version.is_empty() && !version.contains(char::is_whitespace)).then_some(version)
}

/// Validates `tar -tzf` names and `tar -tvzf` file types against the release
/// layout (`<root>/`, `<root>/instrukt`, `<root>/README.md`), rejecting
/// symlinks, hardlinks, devices, path traversal, and unexpected entries.
pub(crate) fn inspect_tar_members(
    root_name: &str,
    names_output: &str,
    verbose_output: &str,
) -> Result<(), String> {
    let verbose_lines: Vec<&str> = verbose_output
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    for line in &verbose_lines {
        let Some(kind) = line.chars().next() else {
            continue;
        };
        if !matches!(kind, '-' | 'd') {
            return Err(format!(
                "release archive contains disallowed entry type `{kind}`"
            ));
        }
    }

    let name_lines: Vec<&str> = names_output
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    if name_lines.len() != verbose_lines.len() {
        return Err("release archive member listing count mismatch".into());
    }

    let root_dir = format!("{root_name}/");
    let expected_bin = format!("{root_name}/instrukt");
    let expected_readme = format!("{root_name}/README.md");
    let mut binary_count = 0usize;
    let mut readme_count = 0usize;

    for raw in name_lines {
        let entry = raw.strip_prefix("./").unwrap_or(raw);
        if entry.starts_with('/') || entry.contains('\\') || entry.split('/').any(|seg| seg == "..")
        {
            return Err(format!("release archive contains unsafe path `{raw}`"));
        }
        if entry == root_name || entry == root_dir {
            continue;
        }
        if entry == expected_bin {
            binary_count += 1;
        } else if entry == expected_readme {
            readme_count += 1;
        } else {
            return Err(format!(
                "release archive contains unexpected member `{raw}`"
            ));
        }
    }

    if binary_count != 1 || readme_count != 1 {
        return Err(format!(
            "release archive missing required members (instrukt={binary_count}, README.md={readme_count})"
        ));
    }
    Ok(())
}

/// Result returned by the narrow release-only self-installation bootstrap
/// (`scripts/install.sh` on macOS).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelfInstallOutcome {
    pub version: String,
    pub destination: PathBuf,
    pub signing: Option<SigningOutcome>,
}

/// Downloads, verifies (`SHA256SUMS` + tar layout/types + runnable `--version`
/// identity), signs on live macOS destinations, and atomically installs
/// `install_target` onto `destination`. Private staging under
/// `state/.self-update-staging-*` is removed on every exit path.
pub(crate) fn download_and_install_binary(
    home: &Home,
    api_url: &str,
    destination: &InstallDestination,
    install_target: &InstallTarget,
    expected_snapshot: Option<&TargetSnapshot>,
    meter: Option<&CallMeter>,
) -> Result<Option<SigningOutcome>, String> {
    let target = host_target_triple().map_err(|err| err.to_string())?;
    let checksums_text = match &install_target.preloaded_checksums {
        Some(text) => text.clone(),
        None => {
            check_download_url(&install_target.checksums_url, api_url)?;
            let bytes = download_bytes(&install_target.checksums_url, MAX_CHECKSUMS_BYTES, meter)?;
            String::from_utf8(bytes)
                .map_err(|err| format!("downloaded SHA256SUMS is not UTF-8: {err}"))?
        }
    };

    let parsed =
        parse_checksum_for_target(&checksums_text, target).map_err(|err| err.to_string())?;
    if parsed.identity != install_target.expected_release {
        return Err(format!(
            "SHA256SUMS identity `{}` does not match expected release `{}`",
            parsed.identity, install_target.expected_release
        ));
    }
    if let Some(expected_sha) = &install_target.expected_sha256
        && &parsed.sha256 != expected_sha
    {
        return Err("SHA256SUMS digest drifted between poll and install".into());
    }

    let archive_url = install_target
        .archive_url
        .as_deref()
        .filter(|_| install_target.archive_name.as_deref() == Some(parsed.archive_name.as_str()))
        .map(str::to_owned)
        .or_else(|| {
            install_target
                .assets
                .iter()
                .find(|asset| asset.name == parsed.archive_name)
                .map(|asset| asset.download_url.clone())
        })
        .ok_or_else(|| {
            format!(
                "release {} has no downloadable asset matching `{}`",
                install_target.tag, parsed.archive_name
            )
        })?;
    check_download_url(&archive_url, api_url)?;

    let archive_bytes = download_bytes(&archive_url, MAX_ARCHIVE_BYTES, meter)?;
    let actual_sha = hex::encode(Sha256::digest(&archive_bytes));
    if actual_sha != parsed.sha256 {
        return Err(format!(
            "checksum mismatch for {}: expected {}, got {actual_sha}",
            parsed.archive_name, parsed.sha256
        ));
    }

    fsx::create_dir_all(home.state_dir())
        .map_err(|err| format!("cannot create state directory for staging: {err}"))?;
    let staging = fsx::temp_dir_in(
        tempfile::Builder::new().prefix(".self-update-staging-"),
        home.state_dir(),
    )
    .map_err(|err| format!("cannot create self-update staging directory: {err}"))?;
    fsx::set_permissions(staging.path(), std::fs::Permissions::from_mode(0o700))
        .map_err(|err| format!("cannot restrict self-update staging permissions: {err}"))?;

    let archive_path = staging.path().join(&parsed.archive_name);
    fsx::write(&archive_path, &archive_bytes)
        .map_err(|err| format!("cannot write staged archive: {err}"))?;

    let archive_arg = archive_path.display().to_string();
    let names = Invocation::program("tar", &["-tzf", &archive_arg])
        .run(Duration::from_secs(30))
        .map_err(|err| format!("tar member listing failed: {err}"))?;
    if !names.success {
        return Err(format!(
            "tar -tzf rejected {}: {}",
            parsed.archive_name,
            names.stderr.trim()
        ));
    }
    let verbose = Invocation::program("tar", &["-tvzf", &archive_arg])
        .run(Duration::from_secs(30))
        .map_err(|err| format!("tar verbose listing failed: {err}"))?;
    if !verbose.success {
        return Err(format!(
            "tar -tvzf rejected {}: {}",
            parsed.archive_name,
            verbose.stderr.trim()
        ));
    }

    let root_name = parsed.archive_name.trim_end_matches(".tar.gz");
    inspect_tar_members(root_name, &names.stdout, &verbose.stdout)?;

    let extract = Invocation::program(
        "tar",
        &[
            "-xzf",
            &archive_arg,
            "-C",
            &staging.path().display().to_string(),
        ],
    )
    .run(Duration::from_secs(60))
    .map_err(|err| format!("extracting release archive failed: {err}"))?;
    if !extract.success {
        return Err(format!(
            "tar -xzf failed for {}: {}",
            parsed.archive_name,
            extract.stderr.trim()
        ));
    }

    let staged_binary = staging.path().join(root_name).join("instrukt");
    let signing = verify_and_install_staged_binary(
        home,
        &staged_binary,
        destination,
        &install_target.expected_release,
        expected_snapshot,
        None,
    )?;

    drop(staging);
    Ok(signing)
}

/// Verifies a staged regular executable against `expected_release`, signs and
/// strictly verifies it on live macOS destinations, and atomically installs its
/// verified bytes onto `destination`.
pub(crate) fn verify_and_install_staged_binary(
    home: &Home,
    staged_binary: &Path,
    destination: &InstallDestination,
    expected_release: &str,
    expected_snapshot: Option<&TargetSnapshot>,
    limit: Option<Limit>,
) -> Result<Option<SigningOutcome>, String> {
    let require_signing = cfg!(target_os = "macos") && destination.is_live();
    let paths = SigningStorePaths::from_home(home);
    let tools = SigningTools::system();
    let signing = stage_sign_verify_and_replace(&StageInstallRequest {
        staged_binary,
        target_path: destination.path(),
        expected_release,
        expected_snapshot,
        signing: require_signing.then_some(SigningStageConfig {
            paths: &paths,
            tools: &tools,
            limit,
        }),
    })?;
    if let Some(ref outcome) = signing {
        tracing::info!(
            event = "macos_binary_signed",
            authority = %outcome.authority,
            fingerprint = %outcome.fingerprint,
            identifier = %outcome.identifier,
            authority_created = outcome.authority_created,
        );
    }
    Ok(signing)
}

/// Narrow release-only self-installation bootstrap used by `scripts/install.sh`
/// on macOS. Installs only a verified copy of `std::env::current_exe()`,
/// refusing development builds and non-absolute or symlink destinations.
pub fn install_self_executable(
    home: &Home,
    destination: &Path,
) -> Result<SelfInstallOutcome, String> {
    if instrukt_core::BUILD != BuildIdentity::Release {
        return Err(
            "install-self requires a release-authority instrukt binary; development builds cannot install into live destinations"
                .into(),
        );
    }
    if !destination.is_absolute() {
        return Err(format!(
            "install-self destination `{}` must be an absolute path",
            destination.display()
        ));
    }
    let parent = destination.parent().ok_or_else(|| {
        format!(
            "install-self destination `{}` has no parent directory",
            destination.display()
        )
    })?;
    if !parent.exists() {
        fsx::create_dir_all(parent).map_err(|err| {
            format!(
                "cannot create install directory `{}`: {err}",
                parent.display()
            )
        })?;
    }
    verify_target_path(destination)?;
    let self_exe = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map_err(|err| format!("cannot locate running instrukt executable: {err}"))?;
    let dest = InstallDestination::Live {
        path: destination.to_path_buf(),
    };
    let signing = verify_and_install_staged_binary(
        home,
        &self_exe,
        &dest,
        instrukt_core::BUILD_VERSION,
        None,
        None,
    )?;
    Ok(SelfInstallOutcome {
        version: instrukt_core::BUILD_VERSION.to_owned(),
        destination: destination.to_path_buf(),
        signing,
    })
}

/// Signing parameters supplied to [`stage_sign_verify_and_replace`] on live
/// macOS installations and focused signing-pipeline tests.
pub struct SigningStageConfig<'a> {
    pub paths: &'a SigningStorePaths,
    pub tools: &'a SigningTools,
    pub limit: Option<Limit>,
}

/// Parameters for one staged verify -> optional sign -> atomic replace step.
pub struct StageInstallRequest<'a> {
    pub staged_binary: &'a Path,
    pub target_path: &'a Path,
    pub expected_release: &'a str,
    pub expected_snapshot: Option<&'a TargetSnapshot>,
    pub signing: Option<SigningStageConfig<'a>>,
}

/// Core stage -> optional sign+verify -> runnable version re-check ->
/// snapshot revalidation -> atomic rename pipeline shared by live installation
/// and focused integration tests.
pub fn stage_sign_verify_and_replace(
    req: &StageInstallRequest<'_>,
) -> Result<Option<SigningOutcome>, String> {
    let staged_binary = req.staged_binary;
    let target_path = req.target_path;
    let expected_release = req.expected_release;
    let expected_snapshot = req.expected_snapshot;
    let meta = std::fs::symlink_metadata(staged_binary)
        .map_err(|err| format!("staged binary missing: {err}"))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err("staged instrukt binary is not a regular file".into());
    }
    fsx::set_permissions(staged_binary, std::fs::Permissions::from_mode(0o755))
        .map_err(|err| format!("cannot mark staged binary executable: {err}"))?;

    verify_binary_version(staged_binary, expected_release)?;
    verify_target_path(target_path)?;

    let binary_bytes = std::fs::read(staged_binary)
        .map_err(|err| format!("cannot read verified staged binary: {err}"))?;

    let Some(ref sign_cfg) = req.signing else {
        recheck_target_snapshot(target_path, expected_snapshot)?;
        fsx::atomic_write_with_permissions(
            target_path,
            &binary_bytes,
            std::fs::Permissions::from_mode(0o755),
        )
        .map_err(|err| format!("atomic binary replacement failed: {err}"))?;
        return Ok(None);
    };

    let parent = target_path.parent().ok_or_else(|| {
        format!(
            "install target `{}` has no parent directory",
            target_path.display()
        )
    })?;
    let mut temp = fsx::temp_file_in(parent)
        .map_err(|err| format!("cannot stage candidate beside destination: {err}"))?;
    temp.write_all(&binary_bytes)
        .and_then(|()| temp.as_file().sync_all())
        .map_err(|err| format!("cannot write staged binary copy: {err}"))?;
    fsx::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o755))
        .map_err(|err| format!("cannot mark staged binary copy executable: {err}"))?;
    // Close the descriptor before signing so codesign may replace the staged
    // inode cleanly while `TempPath` still removes the file on any early error.
    let temp_path = temp.into_temp_path();
    let staged_path: &Path = temp_path.as_ref();

    let outcome = sign_and_verify_staged_binary(
        sign_cfg.paths,
        sign_cfg.tools,
        staged_path,
        Some(target_path),
        sign_cfg.limit,
    )
    .map_err(|err| format!("macOS binary signing failed: {err}"))?;

    // Re-verify runnable identity after hardened-runtime signing.
    verify_binary_version(staged_path, expected_release)?;

    // Sync the final signed file before atomic rename.
    let signed_file = std::fs::File::open(staged_path)
        .map_err(|err| format!("cannot reopen signed staged binary: {err}"))?;
    signed_file
        .sync_all()
        .map_err(|err| format!("cannot sync signed staged binary: {err}"))?;
    drop(signed_file);

    verify_target_path(target_path)?;
    recheck_target_snapshot(target_path, expected_snapshot)?;
    fsx::rename(staged_path, target_path)
        .map_err(|err| format!("atomic signed binary replacement failed: {err}"))?;

    Ok(Some(outcome))
}

fn recheck_target_snapshot(
    target_path: &Path,
    expected_snapshot: Option<&TargetSnapshot>,
) -> Result<(), String> {
    if let Some(expected) = expected_snapshot {
        let current = TargetSnapshot::capture(target_path)?;
        if &current != expected {
            return Err("install target changed underneath self-update before replacement".into());
        }
    }
    Ok(())
}

#[derive(serde::Deserialize)]
struct InstallReportFindings {
    #[serde(default)]
    findings: Vec<String>,
}

/// Extracts the actionable failure detail from a non-zero `instrukt install`
/// or `instrukt install --check` invocation. Prefers structured JSON
/// `findings` from stdout over the generic stderr closing line, and falls back
/// to preserving stderr and stdout when no JSON findings were emitted.
fn install_failure_detail(stdout: &str, stderr: &str) -> String {
    if let Ok(report) = serde_json::from_str::<InstallReportFindings>(stdout) {
        let findings: Vec<&str> = report
            .findings
            .iter()
            .map(String::as_str)
            .map(str::trim)
            .filter(|finding| !finding.is_empty())
            .collect();
        if !findings.is_empty() {
            return findings.join("; ");
        }
    }
    match (stderr.trim(), stdout.trim()) {
        ("", "") => "exited non-zero without output".to_owned(),
        (err, "") => err.to_owned(),
        ("", out) => out.to_owned(),
        (err, out) => format!("{err}; {out}"),
    }
}

/// Runs `<target_binary> install --json` (or `--self-update-from-service --json`
/// inside the owned runner service) against `home`.
pub(crate) fn invoke_install(
    target_binary: &Path,
    home: &Home,
    from_service: bool,
) -> Result<(), String> {
    let args: &[&str] = if from_service {
        &["install", "--self-update-from-service", "--json"]
    } else {
        &["install", "--json"]
    };
    let done = Invocation::program(&target_binary.display().to_string(), args)
        .env("INSTRUKT_HOME", &home.root().display().to_string())
        .run(INSTALL_TIMEOUT)
        .map_err(|err| format!("running post-update `instrukt install` failed: {err}"))?;
    if !done.success {
        let detail = install_failure_detail(&done.stdout, &done.stderr);
        return Err(format!("post-update `instrukt install` failed: {detail}"));
    }
    Ok(())
}

/// Deterministic local post-install health assessment:
/// 1. `<target_binary> --version` matches `expected_release`,
/// 2. `<target_binary> install --check --json` exits 0 (zero unmet findings),
/// 3. current-schema global configuration loads cleanly.
pub(crate) fn assess_installed_binary(
    target_binary: &Path,
    home: &Home,
    expected_release: &str,
) -> Result<(), String> {
    verify_binary_version(target_binary, expected_release)?;
    let check = Invocation::program(
        &target_binary.display().to_string(),
        &["install", "--check", "--json"],
    )
    .env("INSTRUKT_HOME", &home.root().display().to_string())
    .run(CHECK_TIMEOUT)
    .map_err(|err| format!("post-install `instrukt install --check` failed to run: {err}"))?;
    if !check.success {
        let detail = install_failure_detail(&check.stdout, &check.stderr);
        return Err(format!(
            "post-install `instrukt install --check` reported unmet findings: {detail}"
        ));
    }
    Configuration::load_global(&home.opened(Opening::Diagnostic))
        .map_err(|err| format!("global configuration unreadable after update: {err}"))?;
    Ok(())
}

pub(crate) fn read_binary_version(binary: &Path) -> Result<String, String> {
    let done = Invocation::program(&binary.display().to_string(), &["--version"])
        .run(VERSION_TIMEOUT)
        .map_err(|err| format!("failed to run `--version` on {}: {err}", binary.display()))?;
    if !done.success {
        return Err(format!(
            "`--version` exited non-zero on {}: {}",
            binary.display(),
            done.stderr.trim()
        ));
    }
    let Some(reported) = parse_reported_version(&done.stdout) else {
        return Err(format!(
            "unexpected `--version` output `{}`",
            done.stdout.trim()
        ));
    };
    Ok(reported.to_owned())
}

pub(crate) fn verify_binary_version(binary: &Path, expected_release: &str) -> Result<(), String> {
    let reported = read_binary_version(binary)?;
    if reported != expected_release {
        return Err(format!(
            "binary version mismatch: expected `{expected_release}`, reported `{reported}`"
        ));
    }
    Ok(())
}

fn download_bytes(
    url: &str,
    max_bytes: usize,
    meter: Option<&CallMeter>,
) -> Result<Vec<u8>, String> {
    let client = build_client(&ClientConfig {
        connect_timeout: Duration::from_secs(10),
        request_timeout: DOWNLOAD_TIMEOUT,
        user_agent: format!("instrukt/{}", instrukt_core::BUILD_VERSION),
        follow_redirects: true,
    })
    .map_err(|err| format!("failed to build download HTTP client: {err}"))?;

    instrukt_outside::runtime::block_on(async {
        let req = client.get(url);
        let response = match meter {
            Some(meter) => {
                let key = CallKey::new(
                    "github",
                    redact_url(url).trim_end_matches('/').to_owned(),
                    "runner.self_update",
                );
                send_metered(req, meter, &key, ChargeRule::AllCharged).await
            }
            None => req.send().await,
        }
        .map_err(|err| format!("download failed: {}", err.without_url()))?;
        let status = response.status();
        if !status.is_success() {
            return Err(format!("download returned HTTP {}", status.as_u16()));
        }
        read_bounded_body(response, max_bytes)
            .await
            .map_err(|err| format!("reading download body failed: {err}"))
    })
    .map_err(|err| format!("async runtime unavailable for download: {err}"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_build_guard_allows_only_isolated_dirs_outside_live_bin_and_home() {
        let user_home = Path::new("/tmp/test-user");
        let xdg_bin = Path::new("/tmp/test-xdg-bin");

        assert!(is_allowed_dev_install_dir(
            Path::new("/tmp/test-isolated/bin"),
            user_home,
            Some(xdg_bin)
        ));
        assert!(!is_allowed_dev_install_dir(
            Path::new("relative/bin"),
            user_home,
            Some(xdg_bin)
        ));
        assert!(!is_allowed_dev_install_dir(
            &user_home.join(".local/bin"),
            user_home,
            Some(xdg_bin)
        ));
        assert!(!is_allowed_dev_install_dir(
            &user_home.join(".local/bin/sub"),
            user_home,
            Some(xdg_bin)
        ));
        assert!(!is_allowed_dev_install_dir(
            xdg_bin,
            user_home,
            Some(xdg_bin)
        ));
        assert!(!is_allowed_dev_install_dir(
            &user_home.join(".instrukt/bin"),
            user_home,
            Some(xdg_bin)
        ));
    }

    #[test]
    fn tar_inspection_accepts_canonical_layout_and_rejects_symlinks_traversal_and_extras() {
        let root = "instrukt-v0.1.1-aarch64-apple-darwin";
        let names = format!("{root}/\n{root}/instrukt\n{root}/README.md\n");
        let verbose = format!(
            "drwxr-xr-x 0 user staff 0 Dec 4 19:00 {root}/\n\
             -rwxr-xr-x 0 user staff 123 Dec 4 19:00 {root}/instrukt\n\
             -rw-r--r-- 0 user staff 45 Dec 4 19:00 {root}/README.md\n"
        );
        assert!(inspect_tar_members(root, &names, &verbose).is_ok());

        // Reject symlink entry
        let sym_verbose = format!(
            "drwxr-xr-x 0 user staff 0 Dec 4 19:00 {root}/\n\
             lrwxr-xr-x 0 user staff 0 Dec 4 19:00 {root}/instrukt -> /bin/sh\n\
             -rw-r--r-- 0 user staff 45 Dec 4 19:00 {root}/README.md\n"
        );
        assert!(inspect_tar_members(root, &names, &sym_verbose).is_err());

        // Reject path traversal
        let traversal_names = format!("{root}/\n../evil\n{root}/instrukt\n{root}/README.md\n");
        let traversal_verbose = format!(
            "drwxr-xr-x 0 user staff 0 Dec 4 19:00 {root}/\n\
             -rw-r--r-- 0 user staff 1 Dec 4 19:00 ../evil\n\
             -rwxr-xr-x 0 user staff 123 Dec 4 19:00 {root}/instrukt\n\
             -rw-r--r-- 0 user staff 45 Dec 4 19:00 {root}/README.md\n"
        );
        assert!(inspect_tar_members(root, &traversal_names, &traversal_verbose).is_err());

        // Reject unexpected extra member
        let extra_names = format!("{root}/\n{root}/instrukt\n{root}/README.md\n{root}/extra\n");
        let extra_verbose = format!(
            "drwxr-xr-x 0 user staff 0 Dec 4 19:00 {root}/\n\
             -rwxr-xr-x 0 user staff 123 Dec 4 19:00 {root}/instrukt\n\
             -rw-r--r-- 0 user staff 45 Dec 4 19:00 {root}/README.md\n\
             -rw-r--r-- 0 user staff 1 Dec 4 19:00 {root}/extra\n"
        );
        assert!(inspect_tar_members(root, &extra_names, &extra_verbose).is_err());
    }

    #[test]
    fn parse_reported_version_extracts_exact_release_identity() {
        assert_eq!(parse_reported_version("instrukt 0.1.1\n"), Some("0.1.1"));
        assert_eq!(
            parse_reported_version("instrukt 0.1.0+edge.bbbbbbbbbbbb\n"),
            Some("0.1.0+edge.bbbbbbbbbbbb")
        );
        assert_eq!(parse_reported_version("other 0.1.1\n"), None);
        assert_eq!(parse_reported_version("instrukt \n"), None);
    }

    #[test]
    fn install_failure_detail_extracts_json_findings_over_stderr_closing_line() {
        let report = r#"{
            "resources": [{"name": "nats", "disposition": "unmet"}],
            "findings": [
                "runtime project /work/a: unreachable",
                "fleet NATS: connection timed out"
            ],
            "notices": []
        }"#;
        let closing = "instrukt: the installation is incomplete; resolve each entry of the output's `findings` and run `instrukt install` again\n";
        insta::assert_snapshot!(
            install_failure_detail(report, closing),
            @"runtime project /work/a: unreachable; fleet NATS: connection timed out"
        );
    }

    #[test]
    fn install_failure_detail_returns_stderr_when_stdout_is_empty() {
        insta::assert_snapshot!(
            install_failure_detail("", "instrukt: cannot write pre-migration backup\n"),
            @"instrukt: cannot write pre-migration backup"
        );
    }

    #[test]
    fn destination_resolution_classifies_live_isolated_unmarked_and_refuses_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let user_home = dir.path().join("user");
        let live_home_dir = user_home.join(HOME_DIR_NAME);
        let iso_home_dir = dir.path().join("unmarked-home");
        let iso_bin = dir.path().join("isolated-bin");
        let live_bin = user_home.join(".local/bin");
        let xdg_bin = dir.path().join("xdg-bin");
        std::fs::create_dir_all(&live_home_dir).unwrap();
        std::fs::create_dir_all(&iso_home_dir).unwrap();
        std::fs::create_dir_all(&iso_bin).unwrap();
        std::fs::create_dir_all(&live_bin).unwrap();
        std::fs::create_dir_all(&xdg_bin).unwrap();
        let live_exe = live_bin.join("instrukt");
        std::fs::write(&live_exe, b"bin").unwrap();

        // Release build + real live home + actual installed exe -> Live.
        let empty_env = Env::from_pairs(std::iter::empty::<(&str, &str)>());
        let live_dest = resolve_install_destination_with(
            BuildIdentity::Release,
            &live_home_dir,
            &user_home,
            false,
            &empty_env,
            || Ok(live_exe.clone()),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            live_dest,
            InstallDestination::Live {
                path: live_exe.clone()
            }
        );

        // Release build + unmarked non-live home without explicit isolated dir -> None (never Live).
        assert!(
            resolve_install_destination_with(
                BuildIdentity::Release,
                &iso_home_dir,
                &user_home,
                false,
                &empty_env,
                || Ok(live_exe.clone()),
            )
            .unwrap()
            .is_none()
        );

        // Release build + unmarked non-live home + explicit isolated dir -> Isolated (never Live).
        let iso_env = Env::from_pairs([
            ("INSTRUKT_INSTALL_DIR", iso_bin.to_str().unwrap()),
            ("XDG_BIN_HOME", xdg_bin.to_str().unwrap()),
        ]);
        let iso_dest = resolve_install_destination_with(
            BuildIdentity::Release,
            &iso_home_dir,
            &user_home,
            false,
            &iso_env,
            || Ok(live_exe.clone()),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            iso_dest,
            InstallDestination::Isolated {
                path: iso_bin.join("instrukt")
            }
        );

        // Release build + non-live home targeting XDG_BIN_HOME or live bin is refused.
        let xdg_env = Env::from_pairs([
            ("INSTRUKT_INSTALL_DIR", xdg_bin.to_str().unwrap()),
            ("XDG_BIN_HOME", xdg_bin.to_str().unwrap()),
        ]);
        assert!(
            resolve_install_destination_with(
                BuildIdentity::Release,
                &iso_home_dir,
                &user_home,
                false,
                &xdg_env,
                || Ok(live_exe.clone()),
            )
            .is_err()
        );

        // Development build on live home is always inactive even with INSTRUKT_INSTALL_DIR.
        assert!(
            resolve_install_destination_with(
                BuildIdentity::Development,
                &live_home_dir,
                &user_home,
                false,
                &iso_env,
                || Ok(live_exe.clone()),
            )
            .unwrap()
            .is_none()
        );

        // Marked development home on non-live home with isolated dir -> Isolated.
        assert_eq!(
            resolve_install_destination_with(
                BuildIdentity::Development,
                &iso_home_dir,
                &user_home,
                true,
                &iso_env,
                || Ok(live_exe.clone()),
            )
            .unwrap(),
            Some(InstallDestination::Isolated {
                path: iso_bin.join("instrukt")
            })
        );

        // Symlinked target or parent dir is refused.
        let link_dir = dir.path().join("link-bin");
        std::os::unix::fs::symlink(&iso_bin, &link_dir).unwrap();
        let link_env = Env::from_pairs([("INSTRUKT_INSTALL_DIR", link_dir.to_str().unwrap())]);
        assert!(
            resolve_install_destination_with(
                BuildIdentity::Development,
                &iso_home_dir,
                &user_home,
                false,
                &link_env,
                || Ok(live_exe.clone()),
            )
            .is_err()
        );

        // Live home with divergent INSTRUKT_INSTALL_DIR is refused instead of constructing Isolated.
        assert!(
            resolve_install_destination_with(
                BuildIdentity::Release,
                &live_home_dir,
                &user_home,
                false,
                &iso_env,
                || Ok(live_exe.clone()),
            )
            .is_err()
        );
    }

    #[test]
    fn install_failure_detail_keeps_both_streams_when_non_json_stdout_and_stderr_exist() {
        insta::assert_snapshot!(
            install_failure_detail("unmet: fleet NATS: timed out\n", "instrukt: incomplete\n"),
            @"instrukt: incomplete; unmet: fleet NATS: timed out"
        );
    }
}
