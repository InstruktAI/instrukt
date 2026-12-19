//! Runner's local-only, lock-free `SelfUpdateStanding` implementation and
//! `instrukt events status` `self_update` projection
//! (`project/instrukt/spec/feature/runner/self-update`).

use instrukt_core::config::Configuration;
use instrukt_core::home::{Home, Opening};
use instrukt_core::interfaces::{
    HeldReleaseSummary, SelfUpdateStanding, UpdateAssessment, UpdateFailureStage, UpdateStanding,
    UpdateStandingError, UpdateStandingStatus,
};

use super::_admit::has_reached_held;
use super::_state::{SelfUpdateState, UpdateOutcome, read_state};

/// Runner's implementation of [`SelfUpdateStanding`], wired into
/// `publication::status` by `instrukt-cli`. Strictly local, lock-free,
/// offline, and write-free.
#[derive(Debug, Default, Clone, Copy)]
pub struct Standing;

impl SelfUpdateStanding for Standing {
    fn standing(&self, home: &Home) -> Result<UpdateStanding, UpdateStandingError> {
        let diag = home.opened(Opening::Diagnostic);
        let config = Configuration::load_global(&diag).map_err(|err| UpdateStandingError {
            path: diag.global_config(),
            reason: err.to_string(),
        })?;
        let channel = config
            .release_channel()
            .map_err(|err| UpdateStandingError {
                path: diag.global_config(),
                reason: err.to_string(),
            })?;
        let active_release = instrukt_core::BUILD_VERSION.to_owned();
        let state = read_state(&diag)?;
        Ok(project_standing(channel, active_release, state.as_ref()))
    }
}

fn project_standing(
    channel: instrukt_core::config::ReleaseChannel,
    active_release: String,
    state: Option<&SelfUpdateState>,
) -> UpdateStanding {
    let Some(state) = state else {
        return UpdateStanding {
            channel,
            active_release,
            standing: UpdateStandingStatus::NeverChecked,
            assessment: UpdateAssessment::NotAssessed,
            held_release: None,
            last_checked_at: None,
            last_attempt_at: None,
            last_success_at: None,
            last_assessed_at: None,
            assessed_release: None,
            failure_stage: None,
            last_error: None,
        };
    };

    let held_release = state
        .held_release
        .as_ref()
        .filter(|held| !has_reached_held(&active_release, &held.version))
        .map(HeldReleaseSummary::from);

    let standing = if state.pending_convergence.is_some() {
        UpdateStandingStatus::Pending
    } else if state.last_outcome == Some(UpdateOutcome::Failed) {
        UpdateStandingStatus::Failed
    } else if held_release.is_some() {
        UpdateStandingStatus::Held
    } else if state.last_checked_at.is_some() || state.last_success_at.is_some() {
        UpdateStandingStatus::Ok
    } else {
        UpdateStandingStatus::NeverChecked
    };

    let assessment = if state.pending_convergence.is_some() {
        UpdateAssessment::Pending
    } else {
        state.assessment.unwrap_or(UpdateAssessment::NotAssessed)
    };

    UpdateStanding {
        channel,
        active_release,
        standing,
        assessment,
        held_release,
        last_checked_at: state.last_checked_at,
        last_attempt_at: state.last_attempt_at,
        last_success_at: state.last_success_at,
        last_assessed_at: state.last_assessed_at,
        assessed_release: state.assessed_release.clone(),
        failure_stage: state
            .failure_stage
            .map(crate::self_update::_state::RecordedFailureStage::stage),
        last_error: state.last_error.clone(),
    }
}

/// Builds the `self_update` section of `instrukt events status`, including an
/// explicit `repair_door` for every active failure, unhealthy assessment, held
/// breaking release, or unreadable local-bookkeeping condition.
pub fn events_status_json(home: &Home) -> serde_json::Value {
    match Standing.standing(home) {
        Ok(standing) => {
            let is_local_install_failure = read_state(home).ok().flatten().is_some_and(|state| {
                state
                    .failure_stage
                    .is_some_and(crate::self_update::_state::RecordedFailureStage::is_local_install)
                    || state.failed_local_build.is_some()
            });
            let repair_door: Option<&'static str> = match standing.standing {
                UpdateStandingStatus::Failed => match standing.failure_stage {
                    Some(UpdateFailureStage::Converge | UpdateFailureStage::Assessment) => Some(
                        "inspect `last_error` and run `instrukt install --check` and `instrukt install`; pre-migration backups remain under `~/.instrukt/backups/pre-migrate-*`",
                    ),
                    Some(UpdateFailureStage::Install) if is_local_install_failure => Some(
                        "inspect `last_error`; the previous binary remains intact, newer published releases remain eligible as fallback, and a changed canonical main revision or resolved condition retries on a later due pass",
                    ),
                    Some(UpdateFailureStage::Install) => Some(
                        "inspect `last_error`; the previous binary remains intact and the release will be retried on the next due poll",
                    ),
                    Some(UpdateFailureStage::Poll) | None => Some(
                        "inspect `last_error` and restore access to GitHub Releases or repair global configuration",
                    ),
                },
                UpdateStandingStatus::Held => Some(
                    "inspect the held breaking release via `instrukt status` and upgrade deliberately after reviewing its release notes, then run `instrukt install`",
                ),
                UpdateStandingStatus::NeverChecked
                | UpdateStandingStatus::Ok
                | UpdateStandingStatus::Pending => {
                    if standing.assessment == UpdateAssessment::Unhealthy {
                        Some(
                            "run `instrukt install --check` and `instrukt install` to restore a healthy installation",
                        )
                    } else {
                        None
                    }
                }
            };
            let mut value = standing.to_json();
            if let Some(obj) = value.as_object_mut() {
                obj.insert("repair_door".into(), serde_json::json!(repair_door));
            }
            value
        }
        Err(err) => serde_json::json!({
            "errors": [{"path": err.path, "reason": err.reason}],
            "repair_door": "inspect and repair or move aside the unreadable self-update file above, then allow the next runner wake to refresh standing",
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::self_update::_state::{
        ConvergenceStage, HeldRelease, PendingConvergence, write_state,
    };
    use instrukt_core::config::{GLOBAL_SCHEMA_VERSION, ReleaseChannel};
    use instrukt_core::fsx;
    use jiff::Timestamp;

    fn make_home(channel: &str) -> (tempfile::TempDir, Home) {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.state_dir()).unwrap();
        let yaml = format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nchannel: {channel}\n");
        fsx::atomic_write(&home.global_config(), yaml.as_bytes()).unwrap();
        (dir, home)
    }

    #[test]
    fn standing_reports_never_checked_held_pending_failed_and_unreadable_without_network() {
        let (_dir, home) = make_home("stable");
        let s0 = Standing.standing(&home).unwrap();
        assert_eq!(s0.channel, ReleaseChannel::Stable);
        assert_eq!(s0.active_release, instrukt_core::BUILD_VERSION);
        assert_eq!(s0.standing, UpdateStandingStatus::NeverChecked);
        assert_eq!(s0.assessment, UpdateAssessment::NotAssessed);

        let t0: Timestamp = "2030-01-01T12:00:00Z".parse().unwrap();
        // Held breaking release
        write_state(
            &home,
            &SelfUpdateState {
                last_checked_at: Some(t0),
                held_release: Some(HeldRelease {
                    version: "99.0.0".into(),
                    tag: "v99.0.0".into(),
                    release_url: Some(
                        "https://github.com/InstruktAI/instrukt/releases/tag/v99.0.0".into(),
                    ),
                    detected_at: t0,
                }),
                ..Default::default()
            },
        )
        .unwrap();
        let held = Standing.standing(&home).unwrap();
        assert_eq!(held.standing, UpdateStandingStatus::Held);
        assert_eq!(held.held_release.as_ref().unwrap().version, "99.0.0");
        assert!(events_status_json(&home)["repair_door"].as_str().is_some());

        // Pending convergence overrides held/failed
        write_state(
            &home,
            &SelfUpdateState {
                last_checked_at: Some(t0),
                pending_convergence: Some(PendingConvergence {
                    target_release: instrukt_core::BUILD_VERSION.to_owned(),
                    installed_at: t0,
                    stage: ConvergenceStage::Assess,
                }),
                ..Default::default()
            },
        )
        .unwrap();
        let pending = Standing.standing(&home).unwrap();
        assert_eq!(pending.standing, UpdateStandingStatus::Pending);
        assert_eq!(pending.assessment, UpdateAssessment::Pending);

        // Malformed bookkeeping produces structured error
        std::fs::write(home.self_update_state_file(), b"{bad").unwrap();
        assert!(Standing.standing(&home).is_err());
        let status_json = events_status_json(&home);
        assert!(status_json["errors"].is_array());
        assert!(status_json["repair_door"].as_str().is_some());
    }

    #[test]
    fn install_repair_door_for_published_failure_mentions_next_due_poll() {
        use crate::self_update::_state::{
            InstallFailureSource, RecordedFailureStage, UpdateOutcome,
        };

        let t0: Timestamp = "2030-01-01T12:00:00Z".parse().unwrap();
        let (_dir_stable, home_stable) = make_home("stable");
        write_state(
            &home_stable,
            &SelfUpdateState {
                last_checked_at: Some(t0),
                last_attempt_at: Some(t0),
                last_outcome: Some(UpdateOutcome::Failed),
                failure_stage: Some(RecordedFailureStage::Install(
                    InstallFailureSource::Published,
                )),
                last_error: Some("archive checksum mismatch".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let stable_door = events_status_json(&home_stable)["repair_door"]
            .as_str()
            .unwrap()
            .to_owned();
        insta::assert_snapshot!(
            stable_door,
            @"inspect `last_error`; the previous binary remains intact and the release will be retried on the next due poll"
        );
    }

    #[test]
    fn install_repair_door_for_bookmarked_local_failure_mentions_fallback_and_retry() {
        use crate::self_update::_state::{
            FailedLocalBuild, InstallFailureSource, LocalFailureCause, RecordedFailureStage,
            Sha1Commit, UpdateOutcome,
        };

        let t0: Timestamp = "2030-01-01T12:00:00Z".parse().unwrap();
        let (_dir_edge, home_edge) = make_home("edge");
        write_state(
            &home_edge,
            &SelfUpdateState {
                last_checked_at: Some(t0),
                last_attempt_at: Some(t0),
                last_outcome: Some(UpdateOutcome::Failed),
                failure_stage: Some(RecordedFailureStage::Install(InstallFailureSource::Local)),
                last_error: Some("local release build failed".into()),
                failed_local_build: Some(FailedLocalBuild {
                    commit: Sha1Commit::parse(&"a".repeat(40)).unwrap(),
                    cause: LocalFailureCause::Build,
                }),
                ..Default::default()
            },
        )
        .unwrap();
        let edge_door = events_status_json(&home_edge)["repair_door"]
            .as_str()
            .unwrap()
            .to_owned();
        insta::assert_snapshot!(
            edge_door,
            @"inspect `last_error`; the previous binary remains intact, newer published releases remain eligible as fallback, and a changed canonical main revision or resolved condition retries on a later due pass"
        );
    }

    #[test]
    fn install_repair_door_for_bookmarkless_local_obstruction_mentions_fallback_and_retry() {
        use crate::self_update::_state::{
            InstallFailureSource, RecordedFailureStage, UpdateOutcome,
        };

        let t0: Timestamp = "2030-01-01T12:00:00Z".parse().unwrap();
        let (_dir_edge, home_edge) = make_home("edge");
        write_state(
            &home_edge,
            &SelfUpdateState {
                last_checked_at: Some(t0),
                last_attempt_at: Some(t0),
                last_outcome: Some(UpdateOutcome::Failed),
                failure_stage: Some(RecordedFailureStage::Install(InstallFailureSource::Local)),
                last_error: Some("local edge build prerequisite missing: `rustdoc`".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let edge_door = events_status_json(&home_edge)["repair_door"]
            .as_str()
            .unwrap()
            .to_owned();
        insta::assert_snapshot!(
            edge_door,
            @"inspect `last_error`; the previous binary remains intact, newer published releases remain eligible as fallback, and a changed canonical main revision or resolved condition retries on a later due pass"
        );
    }
}
