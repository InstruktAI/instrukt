//! Atomic local bookkeeping (`state/self-update.json`) and error redaction
//! (`project/instrukt/spec/feature/runner/self-update`).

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
/// absorption (`state/self-update.json` remains bounded under 8 KiB).
pub const MAX_APPLIED_EDGE_IDENTITIES: usize = 16;

/// Maximum length of redacted `last_error` persisted in `state/self-update.json`.
const MAX_ERROR_LEN: usize = 512;

/// Outcome of the most recent self-update attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateOutcome {
    Ok,
    Failed,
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

/// Bounded local self-update bookkeeping persisted atomically (`0600`) under
/// `state/self-update.lock` outside `state/instrukt.db`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SelfUpdateState {
    pub schema_version: u32,
    #[serde(default)]
    pub etag: Option<String>,
    #[serde(default)]
    pub etag_channel: Option<ReleaseChannel>,
    #[serde(default)]
    pub etag_api_url: Option<String>,
    #[serde(default)]
    pub next_poll_at: Option<Timestamp>,
    #[serde(default)]
    pub last_checked_at: Option<Timestamp>,
    #[serde(default)]
    pub last_attempt_at: Option<Timestamp>,
    #[serde(default)]
    pub last_success_at: Option<Timestamp>,
    #[serde(default)]
    pub last_assessed_at: Option<Timestamp>,
    #[serde(default)]
    pub assessed_release: Option<String>,
    #[serde(default)]
    pub applied_edge_identities: Vec<String>,
    #[serde(default)]
    pub last_applied_asset_updated_at: Option<String>,
    #[serde(default)]
    pub held_release: Option<HeldRelease>,
    #[serde(default)]
    pub held_event_emitted_for: Option<String>,
    #[serde(default)]
    pub notified_held_release: Option<String>,
    #[serde(default)]
    pub notified_failure_episode: Option<String>,
    #[serde(default)]
    pub last_outcome: Option<UpdateOutcome>,
    #[serde(default)]
    pub assessment: Option<UpdateAssessment>,
    #[serde(default)]
    pub failure_stage: Option<UpdateFailureStage>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub pending_convergence: Option<PendingConvergence>,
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
/// shapes before persisting an error message into `state/self-update.json`.
pub(crate) fn redact_error(text: &str) -> String {
    let mut out = String::with_capacity(text.len().min(MAX_ERROR_LEN));
    for (idx, word) in text.split_whitespace().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        let trimmed = word
            .trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | ',' | ';' | '"' | '\''));
        if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            let safe = instrukt_outside::http::redact_url(trimmed);
            out.push_str(&word.replace(trimmed, &safe));
        } else if trimmed.starts_with("ghp_")
            || trimmed.starts_with("gho_")
            || trimmed.starts_with("ghs_")
            || trimmed.starts_with("github_pat_")
        {
            out.push_str("<redacted>");
        } else {
            out.push_str(word);
        }
    }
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
    fn redact_error_scrubs_url_userinfo_query_and_tokens() {
        let raw = "download failed for https://user:secret@example.test/releases/v0.2.0?token=abc#frag with ghp_1234567890";
        let redacted = redact_error(raw);
        assert!(!redacted.contains("secret"));
        assert!(!redacted.contains("token=abc"));
        assert!(!redacted.contains("ghp_1234567890"));
        assert!(redacted.contains("https://example.test/releases/v0.2.0"));
    }
}
