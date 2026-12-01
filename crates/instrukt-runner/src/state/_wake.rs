//! Isolated wake-loop state files stored at [`Home::runner_skipped_wake_file`]
//! and [`Home::runner_admission_file`], outside the state database and its
//! writer lock ([`Home::writer_lock_file`]; `project/instrukt/spec/domain/runner`,
//! "Runner background state").

use std::io::ErrorKind;
use std::path::Path;

use instrukt_core::fsx::{self, FsError};
use instrukt_core::home::Home;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::StateError;

/// What the running runner last did with the configuration it admitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AdmissionOutcome {
    Replaced,
    Kept,
}

/// The run loop's last skipped wake, persisted until the next unblocked wake
/// removes [`Home::runner_skipped_wake_file`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SkippedWake {
    pub at: Timestamp,
    pub cause: String,
}

impl SkippedWake {
    /// Renders this skipped wake in the `instrukt events status` JSON shape.
    pub(crate) fn into_json(self) -> serde_json::Value {
        serde_json::json!({
            "at": self.at.to_string(),
            "cause": self.cause,
        })
    }
}

/// The running runner's last configuration admission outcome, persisted at
/// [`Home::runner_admission_file`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RunnerAdmission {
    pub at: Timestamp,
    pub outcome: AdmissionOutcome,
}

impl RunnerAdmission {
    /// Renders this admission outcome in the `instrukt events status` JSON
    /// shape (`admission.runner`).
    pub(crate) fn into_json(self) -> serde_json::Value {
        serde_json::json!({
            "at": self.at.to_string(),
            "outcome": self.outcome,
        })
    }
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), StateError> {
    let bytes = serde_json::to_vec(value).map_err(|error| {
        StateError::Fs(FsError::Write {
            path: path.to_path_buf(),
            source: std::io::Error::other(error),
        })
    })?;
    super::write_bytes(path, &bytes)
}

fn read_json_file<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, StateError> {
    super::refuse_symlink(path)?;
    match std::fs::read(path) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|error| StateError::InvalidFile {
                    path: path.to_path_buf(),
                    message: error.to_string(),
                })
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(source) => Err(StateError::Read {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// Persists or clears the run loop's last skipped wake in
/// [`Home::runner_skipped_wake_file`].
pub(crate) fn record_skipped_wake(
    home: &Home,
    skipped: Option<(Timestamp, &str)>,
) -> Result<(), StateError> {
    let path = home.runner_skipped_wake_file();
    match skipped {
        Some((at, cause)) => write_json(
            &path,
            &SkippedWake {
                at,
                cause: cause.to_owned(),
            },
        ),
        None => {
            super::refuse_symlink(&path)?;
            match fsx::remove_file(&path) {
                Ok(()) => Ok(()),
                Err(source) if source.kind() == ErrorKind::NotFound => Ok(()),
                Err(source) => Err(StateError::Fs(FsError::Write { path, source })),
            }
        }
    }
}

/// Persists the running runner's last configuration admission outcome in
/// [`Home::runner_admission_file`].
pub(crate) fn record_admission_outcome(
    home: &Home,
    at: Timestamp,
    outcome: AdmissionOutcome,
) -> Result<(), StateError> {
    write_json(
        &home.runner_admission_file(),
        &RunnerAdmission { at, outcome },
    )
}

/// Records the run loop's last skipped wake, at `at` for `cause`; `None`
/// removes it, as a wake that is not skipped does.
pub(crate) fn skipped_wake(home: &Home, skipped: Option<(Timestamp, &str)>) {
    if let Err(error) = record_skipped_wake(home, skipped) {
        tracing::error!(event = "runner_skipped_wake_unrecorded", error = %error);
    }
}

/// Records what the run loop did with the configuration it admitted at
/// `at`: replaced the generation in force, or kept it.
pub(crate) fn admission_outcome(home: &Home, at: Timestamp, outcome: AdmissionOutcome) {
    if let Err(error) = record_admission_outcome(home, at, outcome) {
        tracing::error!(event = "runner_admission_unrecorded", error = %error);
    }
}

/// Reads the run loop's last skipped wake without locking or writing disk.
pub(crate) fn read_skipped_wake(home: &Home) -> Result<Option<SkippedWake>, StateError> {
    read_json_file(&home.runner_skipped_wake_file())
}

/// Reads the runner's last configuration admission outcome without locking or
/// writing disk.
pub(crate) fn read_runner_admission(home: &Home) -> Result<Option<RunnerAdmission>, StateError> {
    read_json_file(&home.runner_admission_file())
}

#[cfg(test)]
mod tests {
    use instrukt_core::fsx;
    use instrukt_core::home::Home;
    use jiff::Timestamp;

    use super::{
        AdmissionOutcome, RunnerAdmission, SkippedWake, read_runner_admission, read_skipped_wake,
        record_admission_outcome, record_skipped_wake,
    };
    use crate::state::StateError;

    fn temp_home() -> (tempfile::TempDir, Home) {
        let dir = fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        (dir, home)
    }

    #[test]
    fn skipped_wake_and_admission_round_trip_overwrite_and_clear() {
        let (_dir, home) = temp_home();
        let t1: Timestamp = "2026-11-28T01:00:00Z".parse().unwrap();
        let t2: Timestamp = "2026-11-28T01:05:00Z".parse().unwrap();

        assert_eq!(read_skipped_wake(&home).unwrap(), None);
        assert_eq!(read_runner_admission(&home).unwrap(), None);
        // Clearing an absent skipped-wake file is a no-op and creates no files.
        record_skipped_wake(&home, None).unwrap();
        assert!(!home.runner_skipped_wake_file().exists());

        record_skipped_wake(&home, Some((t1, "dispatch lock held"))).unwrap();
        let loaded_skipped = read_skipped_wake(&home).unwrap().unwrap();
        assert_eq!(
            loaded_skipped,
            SkippedWake {
                at: t1,
                cause: "dispatch lock held".into(),
            }
        );
        assert_eq!(
            loaded_skipped.into_json(),
            serde_json::json!({"at": "2026-11-28T01:00:00Z", "cause": "dispatch lock held"})
        );

        record_skipped_wake(&home, Some((t2, "still busy"))).unwrap();
        assert_eq!(
            read_skipped_wake(&home).unwrap(),
            Some(SkippedWake {
                at: t2,
                cause: "still busy".into(),
            })
        );

        record_skipped_wake(&home, None).unwrap();
        assert_eq!(read_skipped_wake(&home).unwrap(), None);
        assert!(!home.runner_skipped_wake_file().exists());

        record_admission_outcome(&home, t1, AdmissionOutcome::Kept).unwrap();
        let kept = read_runner_admission(&home).unwrap().unwrap();
        assert_eq!(
            kept,
            RunnerAdmission {
                at: t1,
                outcome: AdmissionOutcome::Kept,
            }
        );
        assert_eq!(
            kept.into_json(),
            serde_json::json!({"at": "2026-11-28T01:00:00Z", "outcome": "kept"})
        );

        record_admission_outcome(&home, t2, AdmissionOutcome::Replaced).unwrap();
        let replaced = read_runner_admission(&home).unwrap().unwrap();
        assert_eq!(
            replaced.into_json(),
            serde_json::json!({"at": "2026-11-28T01:05:00Z", "outcome": "replaced"})
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_at_wake_loop_paths_are_refused_on_read_write_and_clear() {
        let (_dir, home) = temp_home();
        fsx::create_dir_all(home.state_dir()).unwrap();
        let target = home.root().join("outside.json");
        std::fs::write(&target, b"{}").unwrap();
        std::os::unix::fs::symlink(&target, home.runner_skipped_wake_file()).unwrap();
        std::os::unix::fs::symlink(&target, home.runner_admission_file()).unwrap();
        let now: Timestamp = "2026-11-28T02:00:00Z".parse().unwrap();

        assert!(matches!(
            read_skipped_wake(&home),
            Err(StateError::Symlink { path }) if path == home.runner_skipped_wake_file()
        ));
        assert!(matches!(
            record_skipped_wake(&home, Some((now, "busy"))),
            Err(StateError::Symlink { path }) if path == home.runner_skipped_wake_file()
        ));
        assert!(matches!(
            record_skipped_wake(&home, None),
            Err(StateError::Symlink { path }) if path == home.runner_skipped_wake_file()
        ));
        assert!(matches!(
            read_runner_admission(&home),
            Err(StateError::Symlink { path }) if path == home.runner_admission_file()
        ));
        assert!(matches!(
            record_admission_outcome(&home, now, AdmissionOutcome::Replaced),
            Err(StateError::Symlink { path }) if path == home.runner_admission_file()
        ));
        assert!(target.exists(), "target of refused symlink stays intact");
    }

    #[test]
    fn corrupt_json_returns_invalid_file_naming_its_path() {
        let (_dir, home) = temp_home();
        fsx::create_dir_all(home.state_dir()).unwrap();
        std::fs::write(home.runner_skipped_wake_file(), b"{not-json").unwrap();
        std::fs::write(
            home.runner_admission_file(),
            b"{\"at\":\"bad\",\"outcome\":\"kept\"}",
        )
        .unwrap();

        assert!(matches!(
            read_skipped_wake(&home),
            Err(StateError::InvalidFile { path, .. }) if path == home.runner_skipped_wake_file()
        ));
        assert!(matches!(
            read_runner_admission(&home),
            Err(StateError::InvalidFile { path, .. }) if path == home.runner_admission_file()
        ));
    }
}
