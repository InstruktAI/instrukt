//! Host-resource admission, bounded disk-pressure alert formatting, and local
//! `instrukt events status` inspection (`project/instrukt/spec/feature/runner/host-resource-admission`,
//! `project/instrukt/spec/feature/runner/anomaly-notification`,
//! `project/instrukt/spec/feature/runner/module-installation`).

pub(crate) mod _directories;

use instrukt_core::config::BYTES_PER_GIB;
use instrukt_core::home::Home;
use instrukt_core::publication::PublishedRecord;
use serde_json::{Value, json};

use crate::event_log::{self, LastStanding};
use crate::events::{EventRef, ReferenceKind};
use crate::maintenance::{DiskHeadroomStalled, UpkeepArea, validate_disk_headroom_stalled_payload};
use crate::state::RunnerState;

pub use _directories::{ResolvedRoot, is_valid_root_label, project_root_label, resolve_local_root};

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
    if occurrence_id.is_empty()
        || occurrence_id.len() > MAX_OCCURRENCE_ID_CHARS
        || !occurrence_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err("invalid disk_headroom occurrence id");
    }
    validate_disk_headroom_stalled_payload(payload)?;

    let core = format!(
        "disk-headroom occ={occurrence_id} dev={} root={} avail={} floor={} partial={} inspect=instrukt events status",
        payload.volume.device,
        payload.volume.root,
        format_gib_floor(payload.available_bytes),
        format_gib_floor(payload.floor_bytes),
        payload.partial,
    );
    if payload.directories.is_empty() {
        return Ok(core.chars().take(MAX_ALERT_REFERENCE_CHARS).collect());
    }

    let suffix = format!(
        " partial={} inspect=instrukt events status",
        payload.partial
    );
    let prefix = format!(
        "disk-headroom occ={occurrence_id} dev={} root={} avail={} floor={}",
        payload.volume.device,
        payload.volume.root,
        format_gib_floor(payload.available_bytes),
        format_gib_floor(payload.floor_bytes),
    );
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

/// Local read-only inspection section for `instrukt events status` under
/// `"disk_headroom"`. Reads committed local standing from the event log without
/// creating a machine ID, sizing directories, mutating state, or requiring
/// event transport. Any read/parse/resolution error is isolated inside the
/// returned JSON object.
pub fn events_status_json(home: &Home) -> Value {
    let machine_id = match instrukt_core::machine::existing_machine_id(home) {
        Ok(Some(id)) => id,
        Ok(None) => {
            return json!({
                "standing": "healthy",
                "active_episode": null,
                "repair_door": null,
            });
        }
        Err(error) => {
            return json!({
                "standing": "error",
                "active_episode": null,
                "errors": [{"stage": "machine_id", "reason": error.to_string()}],
                "repair_door": "inspect machine-id under the instrukt state directory",
            });
        }
    };
    let subject = match EventRef::new(ReferenceKind::Install, &format!("{machine_id}/instrukt")) {
        Ok(subject) => subject,
        Err(error) => {
            return json!({
                "standing": "error",
                "active_episode": null,
                "errors": [{"stage": "subject", "reason": error.to_string()}],
                "repair_door": "inspect machine-id under the instrukt state directory",
            });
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
            return json!({
                "standing": "error",
                "active_episode": null,
                "errors": [{"stage": "event_log", "reason": error.to_string()}],
                "repair_door": "inspect the local state database and run `instrukt install --check`",
            });
        }
    };

    let LastStanding::Stuck { stalled_id, .. } = standing else {
        return json!({
            "standing": "healthy",
            "active_episode": null,
            "repair_door": null,
        });
    };

    let stalled_envelope = match event_log::latest_local_upkeep_stalled(
        &state,
        UpkeepArea::DiskHeadroom.stalled_type(),
        None,
        machine_id.as_str(),
        &subject,
    ) {
        Ok(Some(envelope)) if envelope.id == stalled_id => envelope,
        Ok(_) => {
            return json!({
                "standing": "error",
                "active_episode": null,
                "errors": [{"stage": "event_log", "reason": "open disk headroom occurrence could not be read consistently"}],
                "repair_door": "re-run `instrukt events status` or inspect the local state database",
            });
        }
        Err(error) => {
            return json!({
                "standing": "error",
                "active_episode": null,
                "errors": [{"stage": "event_log", "reason": error.to_string()}],
                "repair_door": "inspect the local state database and run `instrukt install --check`",
            });
        }
    };

    let payload = match crate::maintenance::validate_disk_headroom_stalled(&stalled_envelope.data) {
        Ok(payload) => payload,
        Err(reason) => {
            return json!({
                "standing": "error",
                "active_episode": null,
                "errors": [{"stage": "payload", "reason": reason}],
                "repair_door": "inspect the recorded disk headroom event in the local state database",
            });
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

    let mut out = json!({
        "standing": "stalled",
        "active_episode": {
            "occurrence_id": stalled_envelope.id,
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
        "repair_door": "free disk space on the affected volume above the configured floor plus 5 GiB recovery margin, or adjust global `runner.disk_headroom_floor`",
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
        assert!(reference.contains(&format!("occ={occ}")));
        assert!(reference.contains("dev=16777234"));
        assert!(reference.contains("root=home"));
        assert!(reference.contains("avail=29.9GiB"));
        assert!(reference.contains("floor=30.0GiB"));
        assert!(reference.contains("partial=true"));
        assert!(reference.contains("inspect=instrukt events status"));
        assert!(!reference.chars().any(char::is_control));
        Ok(())
    }

    #[test]
    fn events_status_json_reports_healthy_without_creating_machine_id_or_db()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let home = Home::at_user_home(dir.path().to_path_buf());
        let status = events_status_json(&home);
        assert_eq!(status["standing"], "healthy");
        assert!(status["active_episode"].is_null());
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
        assert_eq!(status["active_episode"]["occurrence_id"], occurrence_id);
        assert_eq!(
            status["active_episode"]["volume"]["resolved"]["resolution"],
            "home"
        );
        assert_eq!(
            status["active_episode"]["directories"][1]["resolved"]["resolution"],
            "project"
        );
        assert_eq!(
            status["active_episode"]["directories"][1]["resolved"]["project"],
            "demo"
        );

        // Moving/removing the checkout surfaces an explicit unresolved entry without failing status.
        std::fs::remove_dir_all(&checkout)?;
        let moved = events_status_json(&home);
        assert_eq!(moved["standing"], "stalled");
        assert_eq!(
            moved["active_episode"]["directories"][1]["resolved"]["resolution"],
            "unresolved"
        );
        Ok(())
    }
}
