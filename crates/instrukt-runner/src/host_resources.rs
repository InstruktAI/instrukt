//! Host-resource admission, bounded disk-pressure alert formatting, and local
//! `instrukt events status` inspection (`project/instrukt/spec/feature/runner/host-resource-admission`,
//! `project/instrukt/spec/feature/runner/anomaly-notification`,
//! `project/instrukt/spec/feature/runner/module-installation`).

pub(crate) mod _directories;
pub(crate) mod _measure;
pub(crate) mod _pressure;

use instrukt_core::config::{
    Admitted, BYTES_PER_GIB, DISK_HEADROOM_RECOVERY_MARGIN_GIB, DiskHeadroomThresholds, Env,
    RUNNER_DISK_HEADROOM_FLOOR_KEY,
};
use instrukt_core::home::Home;
use instrukt_core::publication::PublishedRecord;
use jiff::Timestamp;
use serde_json::{Value, json};

use crate::event_log::{self, LastStanding};
use crate::events::{EventRef, ReferenceKind};
use crate::interfaces::RunnerWiring;
use crate::maintenance::{
    AnnouncePolicy, DiskHeadroomStalled, DiskVolumeRef, ObserveOutcome, UpkeepArea, UpkeepFact,
    UpkeepObservation, read_local_standing, stuck_state_digest,
    validate_disk_headroom_stalled_payload,
};
use crate::reclamation::{PressureBudget, reclaim_for_pressure};
use crate::runner::Considered;
use crate::state::RunnerState;

pub use _directories::{ResolvedRoot, is_valid_root_label, project_root_label, resolve_local_root};
pub use _pressure::{HOST_PRESSURE_SUSTAINED, host_pressure_events_status_json};

/// Ceiling-only constant identity for a disk headroom breach episode so
/// repeated wakes while pressure persists never emit duplicate stalled
/// transitions as free bytes or directory rankings drift.
const DISK_HEADROOM_STUCK_NAMESPACE: &str = "disk_headroom_stuck_v1";

/// Host-resource ceilings enforced synchronously on the runner wake admission seam.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostResourceCeiling {
    DiskHeadroom,
}

/// Why host-resource admission deferred fresh unattended `work`-phase pickup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostDeferReason {
    /// At least one monitored volume remained below the configured floor.
    BelowFloor,
    /// A disk-headroom episode is open and at least one monitored volume is
    /// still below [`DiskHeadroomThresholds::recovery_bytes`].
    AwaitingRecovery,
    /// Volume sampling could not complete cleanly, so admission failed closed.
    MeasurementIncomplete,
    /// Local maintenance standing could not be read or updated.
    StandingUnavailable,
}

/// Synchronous host-resource admission decision for one runner wake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostResourceAdmission {
    Permit,
    Defer {
        ceiling: HostResourceCeiling,
        reason: HostDeferReason,
    },
}

impl HostResourceAdmission {
    /// Whether fresh unattended `work`-phase pickup is permitted on this wake.
    pub fn permits_new_work(self) -> bool {
        matches!(self, Self::Permit)
    }

    /// Checks whether fresh unattended `work`-phase pickup is permitted for
    /// `todo`, logging a structured deferral record when paused.
    pub(crate) fn admit_new_work(
        self,
        project: &instrukt_core::ids::ProjectSlug,
        todo: &instrukt_core::ids::TodoSlug,
        phase: instrukt_core::config::AutostartPhase,
    ) -> bool {
        if self.permits_new_work() {
            return true;
        }
        tracing::debug!(
            event = "todo_host_resource_deferred",
            project = %project,
            todo = %todo,
            phase = phase.as_str(),
        );
        false
    }
}

/// Inputs required to evaluate host-resource admission once per runner wake.
pub struct WakeAdmissionContext<'a> {
    pub home: &'a Home,
    pub state: &'a RunnerState,
    pub env: &'a Env,
    pub admitted: &'a Admitted,
    pub considered: &'a [Considered],
    pub wiring: &'a RunnerWiring,
    pub now: Timestamp,
    pub deferred_reclamation_busy: bool,
    /// True while `instrukt run`'s standing pressure watch owns host-pressure
    /// observation; when false (e.g. `instrukt tick`), `evaluate_wake` falls
    /// back to a one-shot runtime reading.
    pub pressure_watch_active: bool,
}

/// Pure action derived from comparing prior disk-headroom standing against
/// the post-reclamation volume sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiskHeadroomAction {
    PermitUnchanged,
    CommitClearAndPermit,
    CommitStalledAndDefer { device: u64 },
    DeferUnchanged(HostDeferReason),
}

pub(crate) fn decide_disk_headroom(
    standing: &LastStanding,
    sample: &_measure::VolumeSample,
    thresholds: DiskHeadroomThresholds,
) -> DiskHeadroomAction {
    let floor_bytes = thresholds.floor_bytes();
    let recovery_bytes = thresholds.recovery_bytes();
    match standing {
        LastStanding::NotStuck { .. } => {
            if let Some(worst) = sample.least_available_below(floor_bytes) {
                DiskHeadroomAction::CommitStalledAndDefer {
                    device: worst.device,
                }
            } else if sample.incomplete || sample.volumes.is_empty() {
                DiskHeadroomAction::DeferUnchanged(HostDeferReason::MeasurementIncomplete)
            } else {
                DiskHeadroomAction::PermitUnchanged
            }
        }
        LastStanding::Stuck { .. } => {
            if sample.all_at_least(recovery_bytes) {
                DiskHeadroomAction::CommitClearAndPermit
            } else if sample.has_confirmed_below(floor_bytes) {
                DiskHeadroomAction::DeferUnchanged(HostDeferReason::BelowFloor)
            } else if sample.incomplete || sample.volumes.is_empty() {
                DiskHeadroomAction::DeferUnchanged(HostDeferReason::MeasurementIncomplete)
            } else {
                DiskHeadroomAction::DeferUnchanged(HostDeferReason::AwaitingRecovery)
            }
        }
    }
}

/// Whether this computer's disk admits new work now, by the same measure and
/// standing as a wake, which alone cleans up and records a transition.
pub(crate) fn disk_admits(
    home: &Home,
    state: &RunnerState,
    config: &instrukt_core::config::Configuration,
) -> bool {
    let admitted = config
        .runner_disk_headroom()
        .map_err(|error| error.to_string())
        .and_then(|thresholds| {
            let standing = read_local_standing(home, state, UpkeepArea::DiskHeadroom, None)
                .map_err(|error| error.to_string())?;
            let sample = _measure::sample_volumes(home);
            Ok(matches!(
                decide_disk_headroom(&standing.standing, &sample, thresholds),
                DiskHeadroomAction::PermitUnchanged | DiskHeadroomAction::CommitClearAndPermit
            ))
        });
    admitted.unwrap_or_else(|error| {
        tracing::warn!(event = "disk_headroom_unreadable", %error);
        false
    })
}

/// Evaluates host-resource admission synchronously once at the start of a wake
/// (shared by both `instrukt tick` and `instrukt run`).
///
/// Runs without LLM turns or event transport:
/// 1. samples available space across home and present registered checkouts;
/// 2. if any confirmed volume is below the floor, runs bounded synchronous
///    owned reclamation (unless the run loop's deferred reclamation thread is
///    currently running) and re-samples synchronously;
/// 3. reads committed local `UpkeepArea::DiskHeadroom` standing, records any
///    owed stalled/recovered transition, and returns whether fresh unattended
///    `work`-phase pickup is permitted on this wake.
pub fn evaluate_wake(cx: WakeAdmissionContext<'_>) -> HostResourceAdmission {
    if !cx.pressure_watch_active {
        _pressure::evaluate_wake_pressure(
            cx.home,
            cx.state,
            cx.env,
            cx.admitted,
            cx.wiring,
            cx.now,
        );
    }
    let thresholds = match cx.admitted.global().runner_disk_headroom() {
        Ok(thresholds) => thresholds,
        Err(error) => {
            tracing::warn!(event = "disk_headroom_config_unreadable", %error);
            return HostResourceAdmission::Defer {
                ceiling: HostResourceCeiling::DiskHeadroom,
                reason: HostDeferReason::MeasurementIncomplete,
            };
        }
    };

    let floor_bytes = thresholds.floor_bytes();
    let first = _measure::sample_volumes(cx.home);
    let sample = if first.has_confirmed_below(floor_bytes) {
        if cx.deferred_reclamation_busy {
            tracing::info!(
                event = "disk_headroom_reclamation_skipped_busy",
                "skipping synchronous pressure reclamation while deferred reclamation thread is running"
            );
            first
        } else {
            let report = reclaim_for_pressure(
                cx.home,
                cx.env,
                cx.admitted,
                cx.considered,
                cx.wiring,
                PressureBudget::default(),
            );
            tracing::info!(
                event = "disk_headroom_pressure_reclamation",
                todo_paths_staged = report.todo_paths_staged,
                todo_remnants_deleted = report.todo_remnants_deleted,
                ad_hoc_paths_moved = report.ad_hoc_paths_moved,
                ad_hoc_busy = report.ad_hoc_busy,
                budget_exhausted = report.budget_exhausted,
            );
            _measure::sample_volumes(cx.home)
        }
    } else {
        first
    };

    let local_standing =
        match read_local_standing(cx.home, cx.state, UpkeepArea::DiskHeadroom, None) {
            Ok(standing) => standing,
            Err(error) => {
                tracing::warn!(event = "disk_headroom_standing_unreadable", %error);
                return HostResourceAdmission::Defer {
                    ceiling: HostResourceCeiling::DiskHeadroom,
                    reason: HostDeferReason::StandingUnavailable,
                };
            }
        };

    match decide_disk_headroom(&local_standing.standing, &sample, thresholds) {
        DiskHeadroomAction::PermitUnchanged => HostResourceAdmission::Permit,
        DiskHeadroomAction::CommitClearAndPermit => {
            match local_standing.commit_observation(
                cx.home,
                cx.state,
                cx.now,
                AnnouncePolicy::DeferToWake,
                UpkeepObservation::Clear,
            ) {
                Ok(ObserveOutcome::Committed { occurrence_id }) => {
                    tracing::info!(
                        event = "disk_headroom_recovered",
                        occurrence_id = %occurrence_id,
                    );
                    HostResourceAdmission::Permit
                }
                Ok(ObserveOutcome::Unchanged) => HostResourceAdmission::Permit,
                Err(error) => {
                    tracing::warn!(event = "disk_headroom_recovery_record_failed", %error);
                    HostResourceAdmission::Defer {
                        ceiling: HostResourceCeiling::DiskHeadroom,
                        reason: HostDeferReason::StandingUnavailable,
                    }
                }
            }
        }
        DiskHeadroomAction::CommitStalledAndDefer { device } => {
            if let Some(worst) = sample.volumes.iter().find(|v| v.device == device) {
                let (directories, rank_partial) = _measure::rank_directories_on_device(
                    &sample.candidates,
                    device,
                    _measure::RankLimits::default(),
                );
                let partial = sample.incomplete || rank_partial;
                let stuck_state = stuck_state_digest(&[DISK_HEADROOM_STUCK_NAMESPACE]);
                let payload = DiskHeadroomStalled {
                    stuck_state: stuck_state.clone(),
                    floor_bytes,
                    available_bytes: worst.available_bytes,
                    volume: DiskVolumeRef {
                        device: worst.device,
                        root: worst.root.clone(),
                    },
                    directories,
                    partial,
                };
                if let Err(reason) = validate_disk_headroom_stalled_payload(&payload) {
                    tracing::error!(event = "disk_headroom_stalled_payload_invalid", reason,);
                } else {
                    match local_standing.commit_observation(
                        cx.home,
                        cx.state,
                        cx.now,
                        AnnouncePolicy::DeferToWake,
                        UpkeepObservation::stuck(
                            stuck_state,
                            UpkeepFact::DiskHeadroomStalled(payload),
                        ),
                    ) {
                        Ok(ObserveOutcome::Committed { occurrence_id }) => {
                            tracing::warn!(
                                event = "disk_headroom_stalled",
                                occurrence_id = %occurrence_id,
                                device = worst.device,
                                root = %worst.root,
                                available_bytes = worst.available_bytes,
                                floor_bytes,
                                partial,
                            );
                        }
                        Ok(ObserveOutcome::Unchanged) => {}
                        Err(error) => {
                            tracing::warn!(event = "disk_headroom_stall_record_failed", %error);
                        }
                    }
                }
            }
            HostResourceAdmission::Defer {
                ceiling: HostResourceCeiling::DiskHeadroom,
                reason: HostDeferReason::BelowFloor,
            }
        }
        DiskHeadroomAction::DeferUnchanged(reason) => {
            tracing::info!(
                event = "disk_headroom_deferred",
                ?reason,
                "deferring fresh unattended work-phase pickup under disk headroom admission"
            );
            HostResourceAdmission::Defer {
                ceiling: HostResourceCeiling::DiskHeadroom,
                reason,
            }
        }
    }
}

/// Maximum length in Unicode scalar values for a formatted disk-headroom
/// operator-alert reference (shared by shell command and connector routes).
pub const MAX_ALERT_REFERENCE_CHARS: usize = 360;

/// Maximum occurrence ID length accepted when formatting an alert reference.
const MAX_OCCURRENCE_ID_CHARS: usize = 64;

/// Formats `bytes` in GiB with one decimal place truncated toward zero so even
/// a 1-byte shortfall below a whole-GiB floor remains visibly below the floor.
pub fn format_gib_floor(bytes: u64) -> String {
    let tenths = (u128::from(bytes) * 10) / u128::from(BYTES_PER_GIB);
    format!("{}.{}GiB", tenths / 10, tenths % 10)
}

/// Validates and formats a bounded, provider-neutral operator-alert reference
/// for an open `instrukt.upkeep.disk_headroom.stalled` occurrence.
///
/// Reserves volume/measurement/inspection fields first and appends ranked
/// opaque directory estimates up to [`MAX_ALERT_REFERENCE_CHARS`]. Contains no
/// project names, filesystem paths, raw errors, or control characters.
pub fn format_alert_reference(
    occurrence_id: &str,
    payload: &DiskHeadroomStalled,
) -> Result<String, &'static str> {
    format_alert_reference_inner(occurrence_id, None, payload)
}

/// Validates and formats a bounded, provider-neutral operator-alert reference
/// for a remote build computer's `instrukt.upkeep.disk_headroom.stalled`
/// occurrence, reserving the originating computer identity in the prefix.
pub fn format_remote_alert_reference(
    occurrence_id: &str,
    computer: &str,
    payload: &DiskHeadroomStalled,
) -> Result<String, &'static str> {
    if instrukt_core::machine::MachineId::parse(computer).is_none() {
        return Err("invalid disk_headroom originating computer id");
    }
    format_alert_reference_inner(occurrence_id, Some(computer), payload)
}

fn format_alert_reference_inner(
    occurrence_id: &str,
    origin_computer: Option<&str>,
    payload: &DiskHeadroomStalled,
) -> Result<String, &'static str> {
    if occurrence_id.is_empty()
        || occurrence_id.len() > MAX_OCCURRENCE_ID_CHARS
        || !occurrence_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err("invalid disk_headroom occurrence id");
    }
    validate_disk_headroom_stalled_payload(payload)?;

    let suffix = format!(
        " partial={} inspect=instrukt events status",
        payload.partial
    );
    let prefix = match origin_computer {
        Some(computer) => format!(
            "disk-headroom computer={computer} occ={occurrence_id} dev={} root={} avail={} floor={}",
            payload.volume.device,
            payload.volume.root,
            format_gib_floor(payload.available_bytes),
            format_gib_floor(payload.floor_bytes),
        ),
        None => format!(
            "disk-headroom occ={occurrence_id} dev={} root={} avail={} floor={}",
            payload.volume.device,
            payload.volume.root,
            format_gib_floor(payload.available_bytes),
            format_gib_floor(payload.floor_bytes),
        ),
    };
    let mut top = String::new();
    for entry in &payload.directories {
        let item = format!("{}:{}", entry.label, format_gib_floor(entry.size_bytes));
        let candidate_top = if top.is_empty() {
            format!(" top={item}")
        } else {
            format!("{top},{item}")
        };
        if prefix.chars().count() + candidate_top.chars().count() + suffix.chars().count()
            <= MAX_ALERT_REFERENCE_CHARS
        {
            top = candidate_top;
        } else {
            break;
        }
    }
    let assembled = format!("{prefix}{top}{suffix}");
    Ok(assembled.chars().take(MAX_ALERT_REFERENCE_CHARS).collect())
}

fn status_healthy_no_stall() -> Value {
    json!({
        "standing": "healthy",
        "latest_stall": null,
        "repair_door": null,
    })
}

fn status_error(stage: &str, reason: impl Into<String>, repair_door: &str) -> Value {
    json!({
        "standing": "error",
        "latest_stall": null,
        "errors": [{"stage": stage, "reason": reason.into()}],
        "repair_door": repair_door,
    })
}

/// Local read-only inspection section for `instrukt events status` under
/// `"disk_headroom"`. Reads committed local standing from the event log without
/// creating a machine ID, sizing directories, mutating state, or requiring
/// event transport. Identifies and resolves the latest local stall occurrence
/// even after recovery; skips lookup when no prior stall exists. Any
/// read/parse/resolution error is isolated inside the returned JSON object.
pub fn events_status_json(home: &Home) -> Value {
    let machine_id = match instrukt_core::machine::existing_machine_id(home) {
        Ok(Some(id)) => id,
        Ok(None) => return status_healthy_no_stall(),
        Err(error) => {
            return status_error(
                "machine_id",
                error.to_string(),
                "inspect machine-id under the instrukt state directory",
            );
        }
    };
    let subject = match EventRef::new(ReferenceKind::Install, &format!("{machine_id}/instrukt")) {
        Ok(subject) => subject,
        Err(error) => {
            return status_error(
                "subject",
                error.to_string(),
                "inspect machine-id under the instrukt state directory",
            );
        }
    };
    let state = RunnerState::new(home);
    let standing = match event_log::latest_upkeep_standing(
        &state,
        UpkeepArea::DiskHeadroom.stalled_type(),
        UpkeepArea::DiskHeadroom.recovered_type(),
        None,
        machine_id.as_str(),
        &subject,
    ) {
        Ok(standing) => standing,
        Err(error) => {
            return status_error(
                "event_log",
                error.to_string(),
                "inspect the local state database and run `instrukt install --check`",
            );
        }
    };

    let expected_open_id = match standing {
        LastStanding::NotStuck { last_id: None } => return status_healthy_no_stall(),
        LastStanding::NotStuck { last_id: Some(_) } => None,
        LastStanding::Stuck { stalled_id, .. } => Some(stalled_id),
    };
    let is_open = expected_open_id.is_some();

    let stalled_envelope = match event_log::latest_local_upkeep_stalled(
        &state,
        UpkeepArea::DiskHeadroom.stalled_type(),
        None,
        machine_id.as_str(),
        &subject,
    ) {
        Ok(Some(envelope))
            if expected_open_id
                .as_ref()
                .is_none_or(|open_id| envelope.id == *open_id) =>
        {
            envelope
        }
        Ok(None) if !is_open => return status_healthy_no_stall(),
        Ok(_) => {
            return status_error(
                "event_log",
                "open disk headroom occurrence could not be read consistently",
                "re-run `instrukt events status` or inspect the local state database",
            );
        }
        Err(error) => {
            return status_error(
                "event_log",
                error.to_string(),
                "inspect the local state database and run `instrukt install --check`",
            );
        }
    };

    let payload = match crate::maintenance::validate_disk_headroom_stalled(&stalled_envelope.data) {
        Ok(payload) => payload,
        Err(reason) => {
            return status_error(
                "payload",
                reason,
                "inspect the recorded disk headroom event in the local state database",
            );
        }
    };

    let mut errors = Vec::new();
    let records = match PublishedRecord::load_all(home) {
        Ok(records) => records,
        Err(error) => {
            errors.push(json!({"stage": "publication_registry", "reason": error.to_string()}));
            Vec::new()
        }
    };

    let volume_resolution =
        resolve_local_root(home, &records, payload.volume.device, &payload.volume.root);
    let directories: Vec<Value> = payload
        .directories
        .iter()
        .map(|entry| {
            let resolved = resolve_local_root(home, &records, payload.volume.device, &entry.label);
            json!({
                "label": entry.label,
                "size_bytes": entry.size_bytes,
                "size_gib": format_gib_floor(entry.size_bytes),
                "resolved": resolved,
            })
        })
        .collect();

    let repair_door = if is_open {
        Value::String(format!(
            "free disk space on the affected volume above the configured floor plus {DISK_HEADROOM_RECOVERY_MARGIN_GIB} GiB recovery margin, or adjust global `{RUNNER_DISK_HEADROOM_FLOOR_KEY}`"
        ))
    } else {
        Value::Null
    };
    let mut out = json!({
        "standing": if is_open { "stalled" } else { "healthy" },
        "latest_stall": {
            "occurrence_id": stalled_envelope.id,
            "open": is_open,
            "recorded_at": stalled_envelope.time.as_str(),
            "floor_bytes": payload.floor_bytes,
            "floor_gib": format_gib_floor(payload.floor_bytes),
            "available_bytes": payload.available_bytes,
            "available_gib": format_gib_floor(payload.available_bytes),
            "partial": payload.partial,
            "volume": {
                "device": payload.volume.device,
                "root": payload.volume.root,
                "resolved": volume_resolution,
            },
            "directories": directories,
        },
        "repair_door": repair_door,
    });
    if !errors.is_empty()
        && let Some(obj) = out.as_object_mut()
    {
        obj.insert("errors".into(), Value::Array(errors));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::maintenance::{DiskDirectoryEstimate, DiskVolumeRef};

    fn sample_payload() -> DiskHeadroomStalled {
        DiskHeadroomStalled {
            stuck_state: "a".repeat(64),
            floor_bytes: 30 * BYTES_PER_GIB,
            available_bytes: 30 * BYTES_PER_GIB - 1,
            volume: DiskVolumeRef {
                device: 16777234,
                root: "home".into(),
            },
            directories: vec![
                DiskDirectoryEstimate {
                    label: "home:state".into(),
                    size_bytes: 12 * BYTES_PER_GIB,
                },
                DiskDirectoryEstimate {
                    label: "project:0123456789abcdef".into(),
                    size_bytes: 8 * BYTES_PER_GIB,
                },
            ],
            partial: false,
        }
    }

    #[test]
    fn format_gib_floor_truncates_downward_so_one_byte_shortfall_is_visible() {
        assert_eq!(format_gib_floor(0), "0.0GiB");
        assert_eq!(format_gib_floor(BYTES_PER_GIB - 1), "0.9GiB");
        assert_eq!(format_gib_floor(30 * BYTES_PER_GIB), "30.0GiB");
        assert_eq!(format_gib_floor(30 * BYTES_PER_GIB - 1), "29.9GiB");
    }

    #[test]
    fn format_alert_reference_stays_bounded_preserves_core_fields_and_exposes_no_paths()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut payload = sample_payload();
        payload.directories = (0..8)
            .map(|i| DiskDirectoryEstimate {
                label: format!("project:{i:016x}"),
                size_bytes: (10 - i) * BYTES_PER_GIB,
            })
            .collect();
        payload.partial = true;
        let occ = "b".repeat(64);
        let reference = format_alert_reference(&occ, &payload)?;
        assert!(reference.chars().count() <= MAX_ALERT_REFERENCE_CHARS);
        assert!(!reference.chars().any(char::is_control));
        let normalized = reference.replace(&occ, "[OCCURRENCE_ID]");
        insta::assert_snapshot!(
            normalized,
            @"disk-headroom occ=[OCCURRENCE_ID] dev=16777234 root=home avail=29.9GiB floor=30.0GiB top=project:0000000000000000:10.0GiB,project:0000000000000001:9.0GiB,project:0000000000000002:8.0GiB,project:0000000000000003:7.0GiB,project:0000000000000004:6.0GiB partial=true inspect=instrukt events status"
        );
        Ok(())
    }

    #[test]
    fn events_status_json_reports_healthy_without_creating_machine_id_or_db()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let home = Home::at_user_home(dir.path().to_path_buf());
        let status = events_status_json(&home);
        assert_eq!(status["standing"], "healthy");
        assert!(status["latest_stall"].is_null());
        assert!(status["repair_door"].is_null());
        assert!(!home.machine_id_file().exists());
        assert!(!home.state_db_file().exists());
        Ok(())
    }

    #[test]
    fn events_status_json_resolves_open_episode_locally_and_isolates_unresolved_roots()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::MetadataExt as _;

        let dir = tempfile::tempdir()?;
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.state_dir())?;
        let checkout = dir.path().join("demo");
        std::fs::create_dir_all(&checkout)?;
        let home_meta = std::fs::metadata(home.root())?;
        let checkout_meta = std::fs::metadata(&checkout)?;
        let slug = instrukt_core::ids::ProjectSlug::parse("demo")?;
        let proj_label =
            project_root_label(&slug, &checkout, checkout_meta.dev(), checkout_meta.ino());
        std::fs::create_dir_all(home.publication_state_dir())?;
        std::fs::write(
            home.publication_state_dir().join("demo.yaml"),
            format!(
                "project: demo\ncommit: {}\ncheckout: {}\n",
                "a".repeat(40),
                checkout.display()
            ),
        )?;

        let state = RunnerState::new(&home);
        let now: jiff::Timestamp = "2030-01-06T09:00:00Z".parse()?;
        let initial =
            crate::maintenance::read_local_standing(&home, &state, UpkeepArea::DiskHeadroom, None)?;
        let payload = DiskHeadroomStalled {
            stuck_state: "a".repeat(64),
            floor_bytes: 30 * BYTES_PER_GIB,
            available_bytes: 12 * BYTES_PER_GIB,
            volume: DiskVolumeRef {
                device: home_meta.dev(),
                root: "home".into(),
            },
            directories: vec![
                DiskDirectoryEstimate {
                    label: "home:state".into(),
                    size_bytes: 2 * BYTES_PER_GIB,
                },
                DiskDirectoryEstimate {
                    label: proj_label.clone(),
                    size_bytes: BYTES_PER_GIB,
                },
            ],
            partial: false,
        };
        let crate::maintenance::ObserveOutcome::Committed { occurrence_id } = initial
            .commit_observation(
                &home,
                &state,
                now,
                crate::maintenance::AnnouncePolicy::DeferToWake,
                crate::maintenance::UpkeepObservation::stuck(
                    "a".repeat(64),
                    crate::maintenance::UpkeepFact::DiskHeadroomStalled(payload),
                ),
            )?
        else {
            return Err("expected committed stall".into());
        };

        let status = events_status_json(&home);
        assert_eq!(status["standing"], "stalled");
        assert_eq!(status["latest_stall"]["occurrence_id"], occurrence_id);
        assert_eq!(status["latest_stall"]["open"], true);
        assert!(status["repair_door"].is_string());
        assert_eq!(
            status["latest_stall"]["volume"]["resolved"]["resolution"],
            "home"
        );
        assert_eq!(
            status["latest_stall"]["directories"][1]["resolved"]["resolution"],
            "project"
        );
        assert_eq!(
            status["latest_stall"]["directories"][1]["resolved"]["project"],
            "demo"
        );

        // After recovery, standing returns to healthy with no repair door, yet the
        // latest local stall occurrence and its resolved references remain inspectable.
        let while_open =
            crate::maintenance::read_local_standing(&home, &state, UpkeepArea::DiskHeadroom, None)?;
        let _ = while_open.commit_observation(
            &home,
            &state,
            now,
            crate::maintenance::AnnouncePolicy::DeferToWake,
            crate::maintenance::UpkeepObservation::Clear,
        )?;
        let recovered = events_status_json(&home);
        assert_eq!(recovered["standing"], "healthy");
        assert!(recovered["repair_door"].is_null());
        assert_eq!(recovered["latest_stall"]["occurrence_id"], occurrence_id);
        assert_eq!(recovered["latest_stall"]["open"], false);
        assert_eq!(
            recovered["latest_stall"]["volume"]["resolved"]["resolution"],
            "home"
        );
        assert_eq!(
            recovered["latest_stall"]["directories"][1]["resolved"]["project"],
            "demo"
        );

        // Moving/removing the checkout surfaces an explicit unresolved entry without failing status.
        std::fs::remove_dir_all(&checkout)?;
        let moved = events_status_json(&home);
        assert_eq!(moved["standing"], "healthy");
        assert_eq!(moved["latest_stall"]["occurrence_id"], occurrence_id);
        assert_eq!(
            moved["latest_stall"]["directories"][1]["resolved"]["resolution"],
            "unresolved"
        );
        Ok(())
    }

    fn test_reading(device: u64, root: &str, available_bytes: u64) -> _measure::VolumeReading {
        _measure::VolumeReading {
            device,
            root: root.into(),
            available_bytes,
        }
    }

    fn test_sample(
        volumes: Vec<_measure::VolumeReading>,
        incomplete: bool,
    ) -> _measure::VolumeSample {
        _measure::VolumeSample {
            volumes,
            candidates: Vec::new(),
            incomplete,
        }
    }

    fn stuck_standing() -> LastStanding {
        LastStanding::Stuck {
            stalled_id: "occ-1".into(),
            stuck_state: stuck_state_digest(&[DISK_HEADROOM_STUCK_NAMESPACE]),
        }
    }

    #[test]
    fn decide_not_stuck_at_floor_permits_unchanged() -> Result<(), Box<dyn std::error::Error>> {
        let thresholds = DiskHeadroomThresholds::from_floor_gib(30)?;
        assert_eq!(
            decide_disk_headroom(
                &LastStanding::NotStuck { last_id: None },
                &test_sample(
                    vec![test_reading(1, "home", thresholds.floor_bytes())],
                    false
                ),
                thresholds,
            ),
            DiskHeadroomAction::PermitUnchanged
        );
        Ok(())
    }

    #[test]
    fn decide_not_stuck_below_floor_commits_stall_on_least_available_with_device_tiebreak()
    -> Result<(), Box<dyn std::error::Error>> {
        let thresholds = DiskHeadroomThresholds::from_floor_gib(30)?;
        let floor = thresholds.floor_bytes();
        assert_eq!(
            decide_disk_headroom(
                &LastStanding::NotStuck { last_id: None },
                &test_sample(
                    vec![
                        test_reading(20, "project:0123456789abcdef", floor - 10),
                        test_reading(10, "home", floor - 10),
                        test_reading(30, "project:fedcba9876543210", floor - 5),
                    ],
                    false,
                ),
                thresholds,
            ),
            DiskHeadroomAction::CommitStalledAndDefer { device: 10 }
        );
        Ok(())
    }

    #[test]
    fn decide_not_stuck_incomplete_without_confirmed_low_defers_without_opening_stall()
    -> Result<(), Box<dyn std::error::Error>> {
        let thresholds = DiskHeadroomThresholds::from_floor_gib(30)?;
        assert_eq!(
            decide_disk_headroom(
                &LastStanding::NotStuck { last_id: None },
                &test_sample(
                    vec![test_reading(1, "home", thresholds.recovery_bytes())],
                    true,
                ),
                thresholds,
            ),
            DiskHeadroomAction::DeferUnchanged(HostDeferReason::MeasurementIncomplete)
        );
        Ok(())
    }

    #[test]
    fn decide_not_stuck_empty_sample_defers_closed() -> Result<(), Box<dyn std::error::Error>> {
        let thresholds = DiskHeadroomThresholds::from_floor_gib(30)?;
        assert_eq!(
            decide_disk_headroom(
                &LastStanding::NotStuck { last_id: None },
                &test_sample(vec![], false),
                thresholds,
            ),
            DiskHeadroomAction::DeferUnchanged(HostDeferReason::MeasurementIncomplete)
        );
        Ok(())
    }

    #[test]
    fn decide_not_stuck_confirmed_low_dominates_incomplete_peer()
    -> Result<(), Box<dyn std::error::Error>> {
        let thresholds = DiskHeadroomThresholds::from_floor_gib(30)?;
        assert_eq!(
            decide_disk_headroom(
                &LastStanding::NotStuck { last_id: None },
                &test_sample(
                    vec![test_reading(7, "home", thresholds.floor_bytes() - 1)],
                    true,
                ),
                thresholds,
            ),
            DiskHeadroomAction::CommitStalledAndDefer { device: 7 }
        );
        Ok(())
    }

    #[test]
    fn decide_stuck_all_at_recovery_commits_clear_and_permits()
    -> Result<(), Box<dyn std::error::Error>> {
        let thresholds = DiskHeadroomThresholds::from_floor_gib(30)?;
        let recovery = thresholds.recovery_bytes();
        assert_eq!(
            decide_disk_headroom(
                &stuck_standing(),
                &test_sample(
                    vec![
                        test_reading(1, "home", recovery),
                        test_reading(2, "project:0123456789abcdef", recovery + BYTES_PER_GIB),
                    ],
                    false,
                ),
                thresholds,
            ),
            DiskHeadroomAction::CommitClearAndPermit
        );
        Ok(())
    }

    #[test]
    fn decide_stuck_inside_hysteresis_band_awaits_recovery()
    -> Result<(), Box<dyn std::error::Error>> {
        let thresholds = DiskHeadroomThresholds::from_floor_gib(30)?;
        let recovery = thresholds.recovery_bytes();
        assert_eq!(
            decide_disk_headroom(
                &stuck_standing(),
                &test_sample(
                    vec![
                        test_reading(1, "home", recovery),
                        test_reading(2, "project:0123456789abcdef", recovery - 1),
                    ],
                    false,
                ),
                thresholds,
            ),
            DiskHeadroomAction::DeferUnchanged(HostDeferReason::AwaitingRecovery)
        );
        Ok(())
    }

    #[test]
    fn decide_stuck_still_below_floor_defers_without_duplicate_stall()
    -> Result<(), Box<dyn std::error::Error>> {
        let thresholds = DiskHeadroomThresholds::from_floor_gib(30)?;
        assert_eq!(
            decide_disk_headroom(
                &stuck_standing(),
                &test_sample(
                    vec![test_reading(1, "home", thresholds.floor_bytes() - 1)],
                    false,
                ),
                thresholds,
            ),
            DiskHeadroomAction::DeferUnchanged(HostDeferReason::BelowFloor)
        );
        Ok(())
    }

    #[test]
    fn decide_stuck_incomplete_blocks_recovery_even_when_known_volumes_recover()
    -> Result<(), Box<dyn std::error::Error>> {
        let thresholds = DiskHeadroomThresholds::from_floor_gib(30)?;
        assert_eq!(
            decide_disk_headroom(
                &stuck_standing(),
                &test_sample(
                    vec![test_reading(
                        1,
                        "home",
                        thresholds.recovery_bytes() + BYTES_PER_GIB,
                    )],
                    true,
                ),
                thresholds,
            ),
            DiskHeadroomAction::DeferUnchanged(HostDeferReason::MeasurementIncomplete)
        );
        Ok(())
    }
}
