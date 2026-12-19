//! Atomic local bookkeeping (`state/self-update.json`) and error redaction
//! (`project/instrukt/spec/feature/runner/self-update`).

use std::num::NonZeroU64;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use instrukt_core::config::ReleaseChannel;
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::interfaces::{
    HeldReleaseSummary, UpdateAssessment, UpdateFailureStage, UpdateStandingError,
};
use jiff::Timestamp;

/// Current schema version of `state/self-update.json`.
pub const STATE_SCHEMA_VERSION: u32 = 1;

/// Maximum number of recent `edge` build identities retained for replay
/// absorption so `state/self-update.json` stays bounded.
pub const MAX_APPLIED_EDGE_IDENTITIES: usize = 16;

/// Maximum length of redacted `last_error` persisted in `state/self-update.json`.
const MAX_ERROR_LEN: usize = 512;

/// Maximum persisted size of a captured canonical `rust-toolchain(.toml)` pin
/// file used for cheap local preflight rechecks without re-fetching source.
pub const MAX_TOOLCHAIN_PIN_BYTES: usize = 4096;

/// Outcome of the most recent self-update attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateOutcome {
    Ok,
    Failed,
}

/// Source of an `UpdateFailureStage::Install` obstruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallFailureSource {
    Published,
    Local,
}

/// Recorded stage of an active self-update failure, carrying
/// [`InstallFailureSource`] only on the `Install` variant so an install source
/// is unrepresentable without an `Install`-stage failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordedFailureStage {
    Poll,
    Install(InstallFailureSource),
    Converge,
    Assessment,
}

impl RecordedFailureStage {
    pub fn stage(self) -> UpdateFailureStage {
        match self {
            Self::Poll => UpdateFailureStage::Poll,
            Self::Install(_) => UpdateFailureStage::Install,
            Self::Converge => UpdateFailureStage::Converge,
            Self::Assessment => UpdateFailureStage::Assessment,
        }
    }

    pub fn is_local_install(self) -> bool {
        matches!(self, Self::Install(InstallFailureSource::Local))
    }
}

/// Remaining post-replacement convergence stage tracked across an in-service
/// restart (`project/instrukt/spec/domain/runner`, Self-update).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConvergenceStage {
    Converge,
    Assess,
}

/// Pending post-replacement convergence/assessment record for `target_release`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PendingConvergence {
    pub target_release: String,
    pub installed_at: Timestamp,
    pub stage: ConvergenceStage,
}

/// Breaking `stable` release currently held on this computer.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HeldRelease {
    pub version: String,
    pub tag: String,
    #[serde(default)]
    pub release_url: Option<String>,
    pub detected_at: Timestamp,
}

impl From<&HeldRelease> for HeldReleaseSummary {
    fn from(value: &HeldRelease) -> Self {
        Self {
            version: value.version.clone(),
            tag: value.tag.clone(),
            release_url: value.release_url.clone(),
            detected_at: value.detected_at,
        }
    }
}

/// Validated 40-character lowercase hexadecimal Git SHA-1 commit identifier.
///
/// Wraps [`instrukt_core::ids::CommitSha`] and establishes the exact 40-hex
/// SHA-1 invariant once at construction (including deserialization), so callers
/// never re-validate commit identifiers at point of use.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(try_from = "String", into = "String")]
pub struct Sha1Commit(instrukt_core::ids::CommitSha);

impl Sha1Commit {
    pub fn parse(value: &str) -> Result<Self, String> {
        let sha = instrukt_core::ids::CommitSha::parse(value).map_err(|err| err.to_string())?;
        if sha.as_str().len() != 40 {
            return Err(format!(
                "commit `{value}` must be 40 lowercase hexadecimal characters"
            ));
        }
        Ok(Self(sha))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl std::fmt::Display for Sha1Commit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl TryFrom<String> for Sha1Commit {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<Sha1Commit> for String {
    fn from(value: Sha1Commit) -> Self {
        value.0.as_str().to_owned()
    }
}

/// File name of a captured canonical Rust toolchain override file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolchainPinFile {
    RustToolchainToml,
    RustToolchain,
}

impl ToolchainPinFile {
    pub fn file_name(self) -> &'static str {
        match self {
            Self::RustToolchainToml => "rust-toolchain.toml",
            Self::RustToolchain => "rust-toolchain",
        }
    }
}

/// Bounded UTF-8 content of a captured canonical `rust-toolchain(.toml)` file,
/// validated once at construction and deserialization.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ToolchainPinContent(String);

impl ToolchainPinContent {
    pub fn parse(value: String) -> Result<Self, String> {
        if value.trim().is_empty() {
            return Err("toolchain pin content must not be empty".into());
        }
        if value.len() > MAX_TOOLCHAIN_PIN_BYTES {
            return Err(format!(
                "toolchain pin content exceeds {MAX_TOOLCHAIN_PIN_BYTES} bytes"
            ));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ToolchainPinContent {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl From<ToolchainPinContent> for String {
    fn from(value: ToolchainPinContent) -> Self {
        value.0
    }
}

/// Cheap local condition that must clear before retrying the same canonical
/// commit after a preflight refusal, avoiding any canonical source or
/// dependency fetch while blocked (`project/instrukt/spec/domain/runner`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "check", rename_all = "snake_case")]
pub enum PreflightCheck {
    /// Pinned Rust toolchain override file captured from the canonical commit.
    PinnedToolchain {
        file: ToolchainPinFile,
        content: ToolchainPinContent,
    },
    /// Staging and destination volume free-space statistics must be readable.
    VolumeHeadroom,
    /// Machine-local macOS code-signing store must be ready for unattended
    /// live binary signing (`project/instrukt/spec/feature/distribution/release-installer`).
    CodeSigning,
}

/// Typed cause of a failed or blocked local canonical `main` build attempt.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LocalFailureCause {
    /// Host preflight refusal (`PinnedToolchain` or `VolumeHeadroom`);
    /// rechecked cheaply via local checks on later due passes with zero
    /// canonical source or dependency fetches while blocked.
    Preflight { check: PreflightCheck },
    /// Insufficient disk headroom; retrying the same tip requires at least
    /// `required_free_bytes` available on the affected volume.
    Disk { required_free_bytes: NonZeroU64 },
    /// Host release compilation or source-tree validation failed on this exact
    /// canonical commit.
    Build,
}

/// Bounded external-bookkeeping record of the most recent failed local
/// canonical `main` build (`project/instrukt/spec/domain/runner`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FailedLocalBuild {
    pub commit: Sha1Commit,
    pub cause: LocalFailureCause,
}

impl FailedLocalBuild {
    /// Whether this failed revision suppresses rebuilding `tip` without a
    /// changed canonical commit (for `Build`) or without meeting the
    /// recorded headroom threshold (for `Disk`). `Preflight` is evaluated
    /// through its local [`PreflightCheck`] before any source fetch.
    pub fn blocks_same_tip(&self, tip: &Sha1Commit, available_bytes: Option<u64>) -> bool {
        if self.commit != *tip {
            return false;
        }
        match self.cause {
            LocalFailureCause::Build => true,
            LocalFailureCause::Disk {
                required_free_bytes,
            } => available_bytes.is_none_or(|avail| avail < required_free_bytes.get()),
            LocalFailureCause::Preflight { .. } => false,
        }
    }
}

/// Bounded local self-update bookkeeping persisted atomically (`0600`) under
/// `state/self-update.lock` outside `state/instrukt.db`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "RawSelfUpdateState", into = "RawSelfUpdateState")]
pub struct SelfUpdateState {
    pub schema_version: u32,
    pub etag: Option<String>,
    pub etag_channel: Option<ReleaseChannel>,
    pub etag_api_url: Option<String>,
    pub next_poll_at: Option<Timestamp>,
    pub last_checked_at: Option<Timestamp>,
    pub last_attempt_at: Option<Timestamp>,
    pub last_success_at: Option<Timestamp>,
    pub last_assessed_at: Option<Timestamp>,
    pub assessed_release: Option<String>,
    pub applied_edge_identities: Vec<String>,
    pub last_applied_asset_updated_at: Option<String>,
    pub held_release: Option<HeldRelease>,
    pub held_event_emitted_for: Option<String>,
    pub notified_held_release: Option<String>,
    pub notified_failure_episode: Option<String>,
    pub last_outcome: Option<UpdateOutcome>,
    pub assessment: Option<UpdateAssessment>,
    pub failure_stage: Option<RecordedFailureStage>,
    pub last_error: Option<String>,
    pub pending_convergence: Option<PendingConvergence>,
    pub failed_local_build: Option<FailedLocalBuild>,
}

/// Earlier v1 writers also bookmarked failed host tests. Only the persisted
/// representation accepts that cause, so it cannot suppress a release build.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
enum RawFailedLocalBuild {
    Current(FailedLocalBuild),
    Retired {
        commit: Sha1Commit,
        cause: RetiredFailureCause,
    },
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum RetiredFailureCause {
    Test,
}

/// Persisted v1 JSON wire shape for [`SelfUpdateState`]. Enforces that
/// `install_failure_source` appears only alongside `failure_stage: "install"`.
#[derive(serde::Serialize, serde::Deserialize)]
struct RawSelfUpdateState {
    schema_version: u32,
    #[serde(default)]
    etag: Option<String>,
    #[serde(default)]
    etag_channel: Option<ReleaseChannel>,
    #[serde(default)]
    etag_api_url: Option<String>,
    #[serde(default)]
    next_poll_at: Option<Timestamp>,
    #[serde(default)]
    last_checked_at: Option<Timestamp>,
    #[serde(default)]
    last_attempt_at: Option<Timestamp>,
    #[serde(default)]
    last_success_at: Option<Timestamp>,
    #[serde(default)]
    last_assessed_at: Option<Timestamp>,
    #[serde(default)]
    assessed_release: Option<String>,
    #[serde(default)]
    applied_edge_identities: Vec<String>,
    #[serde(default)]
    last_applied_asset_updated_at: Option<String>,
    #[serde(default)]
    held_release: Option<HeldRelease>,
    #[serde(default)]
    held_event_emitted_for: Option<String>,
    #[serde(default)]
    notified_held_release: Option<String>,
    #[serde(default)]
    notified_failure_episode: Option<String>,
    #[serde(default)]
    last_outcome: Option<UpdateOutcome>,
    #[serde(default)]
    assessment: Option<UpdateAssessment>,
    #[serde(default)]
    failure_stage: Option<UpdateFailureStage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    install_failure_source: Option<InstallFailureSource>,
    #[serde(default)]
    last_error: Option<String>,
    #[serde(default)]
    pending_convergence: Option<PendingConvergence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failed_local_build: Option<RawFailedLocalBuild>,
}

impl TryFrom<RawSelfUpdateState> for SelfUpdateState {
    type Error = String;

    fn try_from(raw: RawSelfUpdateState) -> Result<Self, Self::Error> {
        let failure_stage = match (raw.failure_stage, raw.install_failure_source) {
            (None, None) => None,
            (Some(UpdateFailureStage::Poll), None) => Some(RecordedFailureStage::Poll),
            (Some(UpdateFailureStage::Converge), None) => Some(RecordedFailureStage::Converge),
            (Some(UpdateFailureStage::Assessment), None) => Some(RecordedFailureStage::Assessment),
            (Some(UpdateFailureStage::Install), Some(source)) => {
                Some(RecordedFailureStage::Install(source))
            }
            // Shipped v1 state files predate `install_failure_source`; an
            // existing `install` failure written by a shipped binary originated
            // from a published release install.
            (Some(UpdateFailureStage::Install), None) => Some(RecordedFailureStage::Install(
                InstallFailureSource::Published,
            )),
            (other, Some(source)) => {
                return Err(format!(
                    "install_failure_source `{source:?}` is invalid for failure_stage `{other:?}`"
                ));
            }
        };
        Ok(Self {
            schema_version: raw.schema_version,
            etag: raw.etag,
            etag_channel: raw.etag_channel,
            etag_api_url: raw.etag_api_url,
            next_poll_at: raw.next_poll_at,
            last_checked_at: raw.last_checked_at,
            last_attempt_at: raw.last_attempt_at,
            last_success_at: raw.last_success_at,
            last_assessed_at: raw.last_assessed_at,
            assessed_release: raw.assessed_release,
            applied_edge_identities: raw.applied_edge_identities,
            last_applied_asset_updated_at: raw.last_applied_asset_updated_at,
            held_release: raw.held_release,
            held_event_emitted_for: raw.held_event_emitted_for,
            notified_held_release: raw.notified_held_release,
            notified_failure_episode: raw.notified_failure_episode,
            last_outcome: raw.last_outcome,
            assessment: raw.assessment,
            failure_stage,
            last_error: raw.last_error,
            pending_convergence: raw.pending_convergence,
            failed_local_build: match raw.failed_local_build {
                Some(RawFailedLocalBuild::Current(failed)) => Some(failed),
                Some(RawFailedLocalBuild::Retired { .. }) | None => None,
            },
        })
    }
}

impl From<SelfUpdateState> for RawSelfUpdateState {
    fn from(state: SelfUpdateState) -> Self {
        let (failure_stage, install_failure_source) = match state.failure_stage {
            None => (None, None),
            Some(RecordedFailureStage::Poll) => (Some(UpdateFailureStage::Poll), None),
            Some(RecordedFailureStage::Install(source)) => {
                (Some(UpdateFailureStage::Install), Some(source))
            }
            Some(RecordedFailureStage::Converge) => (Some(UpdateFailureStage::Converge), None),
            Some(RecordedFailureStage::Assessment) => (Some(UpdateFailureStage::Assessment), None),
        };
        Self {
            schema_version: state.schema_version,
            etag: state.etag,
            etag_channel: state.etag_channel,
            etag_api_url: state.etag_api_url,
            next_poll_at: state.next_poll_at,
            last_checked_at: state.last_checked_at,
            last_attempt_at: state.last_attempt_at,
            last_success_at: state.last_success_at,
            last_assessed_at: state.last_assessed_at,
            assessed_release: state.assessed_release,
            applied_edge_identities: state.applied_edge_identities,
            last_applied_asset_updated_at: state.last_applied_asset_updated_at,
            held_release: state.held_release,
            held_event_emitted_for: state.held_event_emitted_for,
            notified_held_release: state.notified_held_release,
            notified_failure_episode: state.notified_failure_episode,
            last_outcome: state.last_outcome,
            assessment: state.assessment,
            failure_stage,
            install_failure_source,
            last_error: state.last_error,
            pending_convergence: state.pending_convergence,
            failed_local_build: state.failed_local_build.map(RawFailedLocalBuild::Current),
        }
    }
}

impl Default for SelfUpdateState {
    fn default() -> Self {
        Self {
            schema_version: STATE_SCHEMA_VERSION,
            etag: None,
            etag_channel: None,
            etag_api_url: None,
            next_poll_at: None,
            last_checked_at: None,
            last_attempt_at: None,
            last_success_at: None,
            last_assessed_at: None,
            assessed_release: None,
            applied_edge_identities: Vec::new(),
            last_applied_asset_updated_at: None,
            held_release: None,
            held_event_emitted_for: None,
            notified_held_release: None,
            notified_failure_episode: None,
            last_outcome: None,
            assessment: None,
            failure_stage: None,
            last_error: None,
            pending_convergence: None,
            failed_local_build: None,
        }
    }
}

impl SelfUpdateState {
    /// Records an applied `edge` identity while bounding the retained history
    /// to [`MAX_APPLIED_EDGE_IDENTITIES`].
    pub fn record_applied_edge(&mut self, identity: String, asset_updated_at: Option<String>) {
        self.applied_edge_identities
            .retain(|seen| seen != &identity);
        self.applied_edge_identities.push(identity);
        if self.applied_edge_identities.len() > MAX_APPLIED_EDGE_IDENTITIES {
            let overflow = self.applied_edge_identities.len() - MAX_APPLIED_EDGE_IDENTITIES;
            self.applied_edge_identities.drain(0..overflow);
        }
        if let Some(updated_at) = asset_updated_at {
            self.last_applied_asset_updated_at = Some(updated_at);
        }
    }

    /// Returns the deduplication key for a held-release transition.
    pub fn hold_key(active_release: &str, held_release: &str) -> String {
        format!("{active_release}->{held_release}")
    }
}

/// Lock-free read of `state/self-update.json`; returns `Ok(None)` when absent.
/// Enforces leaf-inclusive symlink confinement and rejects malformed JSON or
/// newer schema versions with structured [`UpdateStandingError`].
pub fn read_state(home: &Home) -> Result<Option<SelfUpdateState>, UpdateStandingError> {
    let raw_path = home.self_update_state_file();
    let confined =
        fsx::confined(&home.state_dir(), Path::new("self-update.json")).map_err(|err| {
            UpdateStandingError {
                path: raw_path.clone(),
                reason: format!("refusing to read self-update state outside home: {err}"),
            }
        })?;
    match std::fs::symlink_metadata(&confined) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(UpdateStandingError {
                path: raw_path,
                reason: "refusing to read self-update state through a symbolic link".into(),
            });
        }
        Ok(meta) if !meta.is_file() => {
            return Err(UpdateStandingError {
                path: raw_path,
                reason: "self-update state path is not a regular file".into(),
            });
        }
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(UpdateStandingError {
                path: raw_path,
                reason: source.to_string(),
            });
        }
    }
    let bytes = std::fs::read(&confined).map_err(|source| UpdateStandingError {
        path: raw_path.clone(),
        reason: source.to_string(),
    })?;
    let state: SelfUpdateState =
        serde_json::from_slice(&bytes).map_err(|err| UpdateStandingError {
            path: raw_path.clone(),
            reason: format!("malformed self-update state JSON: {err}"),
        })?;
    if state.schema_version == 0 {
        return Err(UpdateStandingError {
            path: raw_path,
            reason: "self-update state schema_version must be positive".into(),
        });
    }
    if state.schema_version > STATE_SCHEMA_VERSION {
        return Err(UpdateStandingError {
            path: raw_path,
            reason: format!(
                "self-update state schema_version {} is newer than this instrukt supports ({}); upgrade with `{}`",
                state.schema_version,
                STATE_SCHEMA_VERSION,
                instrukt_core::INSTALLER_COMMAND
            ),
        });
    }
    Ok(Some(state))
}

/// Atomically writes `state/self-update.json` with `0600` permissions after
/// leaf-inclusive symlink confinement checks.
pub fn write_state(home: &Home, state: &SelfUpdateState) -> Result<(), UpdateStandingError> {
    let raw_path = home.self_update_state_file();
    let confined =
        fsx::confined(&home.state_dir(), Path::new("self-update.json")).map_err(|err| {
            UpdateStandingError {
                path: raw_path.clone(),
                reason: format!("refusing to write self-update state outside home: {err}"),
            }
        })?;
    let mut bytes = serde_json::to_vec_pretty(state).map_err(|err| UpdateStandingError {
        path: raw_path.clone(),
        reason: err.to_string(),
    })?;
    bytes.push(b'\n');
    fsx::atomic_write_with_permissions(&confined, &bytes, std::fs::Permissions::from_mode(0o600))
        .map_err(|err| UpdateStandingError {
            path: raw_path,
            reason: err.to_string(),
        })
}

/// Scrubs URL credentials/queries/fragments and common bearer/GitHub token
/// shapes and bounds length before persisting an error message into
/// `state/self-update.json` or emitting an upkeep failure payload.
pub(crate) fn redact_error(text: &str) -> String {
    let mut out = instrukt_outside::http::redact_text(text);
    if out.len() > MAX_ERROR_LEN {
        let mut cut = MAX_ERROR_LEN;
        while cut > 0 && !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
        out.push_str("...");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v1_upgrade_drops_only_the_obsolete_host_test_bookmark() {
        let mut saved = serde_json::json!({
            "schema_version": 1,
            "etag": "keep",
            "failed_local_build": {"commit": "1".repeat(40), "cause": {"kind": "test"}}
        });
        let upgraded: SelfUpdateState = serde_json::from_value(saved.clone()).unwrap();
        assert_eq!(upgraded.etag.as_deref(), Some("keep"));
        assert!(upgraded.failed_local_build.is_none());
        assert!(
            serde_json::to_value(upgraded)
                .unwrap()
                .get("failed_local_build")
                .is_none()
        );

        saved["failed_local_build"]["cause"]["kind"] = "build".into();
        let current: SelfUpdateState = serde_json::from_value(saved.clone()).unwrap();
        let failed = current.failed_local_build.as_ref().unwrap();
        assert!(failed.blocks_same_tip(&failed.commit, None));
        assert_eq!(
            serde_json::to_value(current).unwrap()["failed_local_build"],
            saved["failed_local_build"]
        );

        saved["failed_local_build"]["cause"]["kind"] = "unknown".into();
        assert!(serde_json::from_value::<SelfUpdateState>(saved).is_err());
    }

    #[test]
    fn state_round_trips_0600_refuses_symlinks_and_newer_schema_and_bounds_edge_history() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.state_dir()).unwrap();
        assert!(read_state(&home).unwrap().is_none());

        let mut state = SelfUpdateState::default();
        for idx in 0..20 {
            state.record_applied_edge(
                format!("0.1.0+edge.{idx:012x}"),
                Some(format!("2030-01-01T00:00:{idx:02}Z")),
            );
        }
        assert_eq!(
            state.applied_edge_identities.len(),
            MAX_APPLIED_EDGE_IDENTITIES
        );
        assert_eq!(state.applied_edge_identities[0], "0.1.0+edge.000000000004");
        assert_eq!(
            state.applied_edge_identities.last().unwrap(),
            "0.1.0+edge.000000000013"
        );

        write_state(&home, &state).unwrap();
        let mode = std::fs::symlink_metadata(home.self_update_state_file())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(read_state(&home).unwrap(), Some(state));

        // Newer schema version is refused.
        std::fs::write(home.self_update_state_file(), r#"{"schema_version": 99}"#).unwrap();
        assert!(read_state(&home).is_err());

        // Symlink leaf is refused on both read and write.
        std::fs::remove_file(home.self_update_state_file()).unwrap();
        let outside = dir.path().join("outside.json");
        std::fs::write(&outside, r#"{"schema_version": 1}"#).unwrap();
        std::os::unix::fs::symlink(&outside, home.self_update_state_file()).unwrap();
        assert!(read_state(&home).is_err());
        assert!(write_state(&home, &SelfUpdateState::default()).is_err());
    }

    #[test]
    fn sha1_commit_rejects_64_hex_sha256_value() {
        assert!(Sha1Commit::parse(&"a".repeat(64)).is_err());
    }

    #[test]
    fn read_state_refuses_zero_disk_budget() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.state_dir()).unwrap();
        let raw = format!(
            r#"{{"schema_version":1,"failed_local_build":{{"commit":"{}","cause":{{"kind":"disk","required_free_bytes":0}}}}}}"#,
            "a".repeat(40)
        );
        std::fs::write(home.self_update_state_file(), raw).unwrap();
        assert!(read_state(&home).is_err());
    }

    #[test]
    fn read_state_refuses_preflight_cause_without_check() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.state_dir()).unwrap();
        let raw = format!(
            r#"{{"schema_version":1,"failed_local_build":{{"commit":"{}","cause":{{"kind":"preflight"}}}}}}"#,
            "a".repeat(40)
        );
        std::fs::write(home.self_update_state_file(), raw).unwrap();
        assert!(read_state(&home).is_err());
    }

    #[test]
    fn read_state_refuses_install_failure_source_without_failure_stage() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.state_dir()).unwrap();
        std::fs::write(
            home.self_update_state_file(),
            r#"{"schema_version":1,"install_failure_source":"local"}"#,
        )
        .unwrap();
        assert!(read_state(&home).is_err());
    }

    #[test]
    fn read_state_refuses_install_failure_source_with_non_install_stage() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.state_dir()).unwrap();
        std::fs::write(
            home.self_update_state_file(),
            r#"{"schema_version":1,"failure_stage":"poll","install_failure_source":"local"}"#,
        )
        .unwrap();
        assert!(read_state(&home).is_err());
    }

    #[test]
    fn redact_error_scrubs_url_userinfo_query_and_tokens() {
        let raw = "download failed for https://user:secret@example.test/releases/v0.2.0?token=abc#frag with ghp_1234567890";
        let redacted = redact_error(raw);
        insta::assert_snapshot!(
            redacted,
            @"download failed for https://example.test/releases/v0.2.0 with <redacted>"
        );
    }
}
