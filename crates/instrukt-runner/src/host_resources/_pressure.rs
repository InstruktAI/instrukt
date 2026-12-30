//! Sustained host processor/memory overload detection and local
//! `instrukt events status` inspection
//! (`project/instrukt/spec/feature/runner/host-resource-admission`,
//! `project/instrukt/spec/feature/runner/maintenance-attention`).

use instrukt_core::config::{Admitted, Env};
use instrukt_core::home::Home;
use instrukt_runtime::{HostPressure, HostStrain};
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};

use crate::event_log::{self, LastStanding};
use crate::events::{EventRef, ReferenceKind};
use crate::interfaces::RunnerWiring;
use crate::maintenance::{
    AnnouncePolicy, HostPressureStalled, ObserveOutcome, UpkeepArea, UpkeepFact, UpkeepObservation,
    read_local_standing, runtime_gate, stuck_state_digest, validate_host_pressure_stalled,
    validate_host_pressure_stalled_payload,
};
use crate::state::RunnerState;

/// Continuous `severe` duration on processor or memory required before opening
/// a host-pressure obstruction (`instrukt.upkeep.host_pressure.stalled`).
pub const HOST_PRESSURE_SUSTAINED: SignedDuration = SignedDuration::from_mins(3);

/// Ceiling-only constant identity for a host-pressure episode so shifts
/// between processor and memory (or drops to `elevated`) never emit duplicate
/// stalled transitions while the episode stays open.
const HOST_PRESSURE_STUCK_NAMESPACE: &str = "host_pressure_stuck_v1";

/// Pure action derived from comparing prior `UpkeepArea::HostPressure` standing
/// against the runtime's graded pressure and tracked `severe` start time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HostPressureAction {
    Unchanged,
    CommitStalled {
        strains: Vec<HostStrain>,
        since: Timestamp,
    },
    CommitRecovered,
}

pub(crate) fn decide_host_pressure(
    standing: &LastStanding,
    pressure: &HostPressure,
    severe_since: Option<Timestamp>,
    now: Timestamp,
) -> HostPressureAction {
    match standing {
        LastStanding::NotStuck { .. } => {
            let strains = pressure.severe_compute_strains();
            if strains.is_empty() {
                return HostPressureAction::Unchanged;
            }
            let Some(since) = severe_since else {
                return HostPressureAction::Unchanged;
            };
            if now.duration_since(since) >= HOST_PRESSURE_SUSTAINED {
                HostPressureAction::CommitStalled { strains, since }
            } else {
                HostPressureAction::Unchanged
            }
        }
        LastStanding::Stuck { .. } => {
            if pressure.compute_calm() {
                HostPressureAction::CommitRecovered
            } else {
                HostPressureAction::Unchanged
            }
        }
    }
}

/// In-process tracker held by the standing pressure watch thread. Keeps no
/// durable store of its own; episode history lives solely in the event log.
#[derive(Debug, Default)]
pub(crate) struct PressureTracker {
    severe_since: Option<Timestamp>,
    last_reading: Option<HostPressure>,
    disconnected_at: Option<Timestamp>,
    stalled_checked_for_streak: bool,
}

impl PressureTracker {
    pub(crate) fn observe(&mut self, reading: HostPressure, now: Timestamp) {
        if let Some(lost_at) = self.disconnected_at.take()
            && now.duration_since(lost_at) > HOST_PRESSURE_SUSTAINED
        {
            self.severe_since = None;
            self.stalled_checked_for_streak = false;
        }
        if reading.severe_compute_strains().is_empty() {
            self.severe_since = None;
            self.stalled_checked_for_streak = false;
        } else if self.severe_since.is_none() {
            let since = reading.severe_since.filter(|&ts| ts <= now).unwrap_or(now);
            self.severe_since = Some(since);
            self.stalled_checked_for_streak = false;
        }
        self.last_reading = Some(reading);
    }

    pub(crate) fn connection_lost(&mut self, now: Timestamp) {
        if self.disconnected_at.is_none() {
            self.disconnected_at = Some(now);
        }
    }

    /// Evaluates whether the latest observed reading warrants checking the
    /// event log now and committing an owed transition.
    pub(crate) fn evaluate_reading(
        &mut self,
        home: &Home,
        state: &RunnerState,
        now: Timestamp,
        announce: AnnouncePolicy,
    ) {
        let Some(reading) = self.last_reading.as_ref() else {
            return;
        };
        if reading.compute_calm() {
            let _ = apply_host_pressure(home, state, reading, None, now, announce);
            return;
        }
        if let Some(since) = self.severe_since
            && !self.stalled_checked_for_streak
            && now.duration_since(since) >= HOST_PRESSURE_SUSTAINED
            && apply_host_pressure(home, state, reading, Some(since), now, announce).is_ok()
        {
            self.stalled_checked_for_streak = true;
        }
    }

    /// Idle poll called while the stream stays open without a new change so
    /// sustained `severe` crosses [`HOST_PRESSURE_SUSTAINED`] without polling
    /// the runtime or hitting SQLite while calm or before the deadline.
    pub(crate) fn evaluate_tick(
        &mut self,
        home: &Home,
        state: &RunnerState,
        now: Timestamp,
        announce: AnnouncePolicy,
    ) {
        let (Some(reading), Some(since)) = (self.last_reading.as_ref(), self.severe_since) else {
            return;
        };
        if self.stalled_checked_for_streak || now.duration_since(since) < HOST_PRESSURE_SUSTAINED {
            return;
        }
        if apply_host_pressure(home, state, reading, Some(since), now, announce).is_ok() {
            self.stalled_checked_for_streak = true;
        }
    }
}

pub(crate) fn apply_host_pressure(
    home: &Home,
    state: &RunnerState,
    pressure: &HostPressure,
    severe_since: Option<Timestamp>,
    now: Timestamp,
    announce: AnnouncePolicy,
) -> Result<ObserveOutcome, ()> {
    let local_standing = match read_local_standing(home, state, UpkeepArea::HostPressure, None) {
        Ok(standing) => standing,
        Err(error) => {
            tracing::warn!(event = "host_pressure_standing_unreadable", %error);
            return Err(());
        }
    };
    let observation =
        match decide_host_pressure(&local_standing.standing, pressure, severe_since, now) {
            HostPressureAction::Unchanged => return Ok(ObserveOutcome::Unchanged),
            HostPressureAction::CommitRecovered => UpkeepObservation::Clear,
            HostPressureAction::CommitStalled { strains, since } => {
                let stuck_state = stuck_state_digest(&[HOST_PRESSURE_STUCK_NAMESPACE]);
                let payload = HostPressureStalled {
                    stuck_state: stuck_state.clone(),
                    strains,
                    since,
                };
                if let Err(reason) = validate_host_pressure_stalled_payload(&payload) {
                    tracing::error!(event = "host_pressure_stalled_payload_invalid", reason);
                    return Err(());
                }
                UpkeepObservation::stuck(stuck_state, UpkeepFact::HostPressureStalled(payload))
            }
        };
    match local_standing.commit_observation(home, state, now, announce, observation) {
        Ok(ObserveOutcome::Committed { occurrence_id }) => {
            if pressure.compute_calm() {
                tracing::info!(
                    event = "host_pressure_recovered",
                    occurrence_id = %occurrence_id,
                );
            } else {
                tracing::warn!(
                    event = "host_pressure_stalled",
                    occurrence_id = %occurrence_id,
                );
            }
            Ok(ObserveOutcome::Committed { occurrence_id })
        }
        Ok(ObserveOutcome::Unchanged) => Ok(ObserveOutcome::Unchanged),
        Err(error) => {
            tracing::warn!(event = "host_pressure_transition_record_failed", %error);
            Err(())
        }
    }
}

/// One-shot fallback for `instrukt tick` (and adapters without a standing
/// pressure watch): reads the runtime's current pressure grade and applies
/// sustained-overload transitions using the runtime's `severe_since` timestamp.
pub(crate) fn evaluate_wake_pressure(
    home: &Home,
    state: &RunnerState,
    env: &Env,
    admitted: &Admitted,
    wiring: &RunnerWiring,
    now: Timestamp,
) {
    let global = admitted.global();
    if !runtime_gate(global) {
        return;
    }
    let Ok(runtime) = global.runner_runtime() else {
        return;
    };
    let Ok(adapter) = wiring.runtimes.adapter(runtime.name(), env) else {
        return;
    };
    if !adapter.supports(instrukt_runtime::Capability::HostRoom) {
        return;
    }
    let room = match adapter.room(home) {
        Ok(room) => room,
        Err(error) => {
            tracing::debug!(event = "host_pressure_wake_read_failed", %error);
            return;
        }
    };
    let severe_since = room.pressure.severe_since.filter(|&ts| ts <= now);
    let _ = apply_host_pressure(
        home,
        state,
        &room.pressure,
        severe_since,
        now,
        AnnouncePolicy::AnnounceNow,
    );
}

fn status_healthy_no_stall() -> Value {
    json!({
        "standing": "healthy",
        "latest_stall": null,
    })
}

fn status_error(stage: &str, reason: impl Into<String>) -> Value {
    json!({
        "standing": "error",
        "latest_stall": null,
        "errors": [{"stage": stage, "reason": reason.into()}],
    })
}

/// Local read-only inspection section for `instrukt events status` under
/// `"host_pressure"`. Reads committed local standing from the event log without
/// creating a machine ID, querying the runtime, or mutating state.
pub fn host_pressure_events_status_json(home: &Home) -> Value {
    let machine_id = match instrukt_core::machine::existing_machine_id(home) {
        Ok(Some(id)) => id,
        Ok(None) => return status_healthy_no_stall(),
        Err(error) => return status_error("machine_id", error.to_string()),
    };
    let subject = match EventRef::new(ReferenceKind::Install, &format!("{machine_id}/instrukt")) {
        Ok(subject) => subject,
        Err(error) => return status_error("subject", error.to_string()),
    };
    let state = RunnerState::new(home);
    let standing = match event_log::latest_upkeep_standing(
        &state,
        UpkeepArea::HostPressure.stalled_type(),
        UpkeepArea::HostPressure.recovered_type(),
        None,
        machine_id.as_str(),
        &subject,
    ) {
        Ok(standing) => standing,
        Err(error) => return status_error("event_log", error.to_string()),
    };

    let expected_open_id = match standing {
        LastStanding::NotStuck { last_id: None } => return status_healthy_no_stall(),
        LastStanding::NotStuck { last_id: Some(_) } => None,
        LastStanding::Stuck { stalled_id, .. } => Some(stalled_id),
    };
    let is_open = expected_open_id.is_some();

    let stalled_envelope = match event_log::latest_local_upkeep_stalled(
        &state,
        UpkeepArea::HostPressure.stalled_type(),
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
                "open host pressure occurrence could not be read consistently",
            );
        }
        Err(error) => return status_error("event_log", error.to_string()),
    };

    let payload = match validate_host_pressure_stalled(&stalled_envelope.data) {
        Ok(payload) => payload,
        Err(reason) => return status_error("payload", reason),
    };

    json!({
        "standing": if is_open { "stalled" } else { "healthy" },
        "latest_stall": {
            "occurrence_id": stalled_envelope.id,
            "open": is_open,
            "recorded_at": stalled_envelope.time.as_str(),
            "strains": payload.strains,
            "since": payload.since.to_string(),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use instrukt_runtime::PressureLevel;

    fn ts(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    fn pressure(cpu: PressureLevel, mem: PressureLevel, disk: PressureLevel) -> HostPressure {
        HostPressure {
            processor: cpu,
            memory: mem,
            disk,
            severe_since: None,
        }
    }

    #[test]
    fn brief_severe_below_threshold_emits_nothing_and_sustained_severe_emits_once() {
        let t0 = ts("2030-01-06T09:00:00Z");
        let just_under = t0 + HOST_PRESSURE_SUSTAINED - SignedDuration::from_secs(1);
        let at_threshold = t0 + HOST_PRESSURE_SUSTAINED;
        let cpu_severe = pressure(
            PressureLevel::Severe,
            PressureLevel::None,
            PressureLevel::None,
        );

        assert_eq!(
            decide_host_pressure(
                &LastStanding::NotStuck { last_id: None },
                &cpu_severe,
                Some(t0),
                just_under,
            ),
            HostPressureAction::Unchanged
        );
        assert_eq!(
            decide_host_pressure(
                &LastStanding::NotStuck { last_id: None },
                &cpu_severe,
                Some(t0),
                at_threshold,
            ),
            HostPressureAction::CommitStalled {
                strains: vec![HostStrain::Processor],
                since: t0,
            }
        );
    }

    #[test]
    fn elevated_and_disk_severe_never_open_host_pressure_episode() {
        let t0 = ts("2030-01-06T09:00:00Z");
        let later = t0 + SignedDuration::from_mins(10);
        let elevated = pressure(
            PressureLevel::Elevated,
            PressureLevel::Elevated,
            PressureLevel::Severe,
        );
        assert_eq!(
            decide_host_pressure(
                &LastStanding::NotStuck { last_id: None },
                &elevated,
                Some(t0),
                later,
            ),
            HostPressureAction::Unchanged
        );
    }

    #[test]
    fn open_episode_stays_open_across_strain_shifts_and_elevated_and_closes_only_on_both_none() {
        let t0 = ts("2030-01-06T09:00:00Z");
        let later = t0 + SignedDuration::from_mins(10);
        let stuck = LastStanding::Stuck {
            stalled_id: "occ-1".into(),
            stuck_state: stuck_state_digest(&[HOST_PRESSURE_STUCK_NAMESPACE]),
        };

        // Shifting from processor to memory severe emits nothing.
        assert_eq!(
            decide_host_pressure(
                &stuck,
                &pressure(
                    PressureLevel::None,
                    PressureLevel::Severe,
                    PressureLevel::None
                ),
                Some(t0),
                later,
            ),
            HostPressureAction::Unchanged
        );
        // Dropping to elevated keeps the episode open.
        assert_eq!(
            decide_host_pressure(
                &stuck,
                &pressure(
                    PressureLevel::Elevated,
                    PressureLevel::None,
                    PressureLevel::None
                ),
                None,
                later,
            ),
            HostPressureAction::Unchanged
        );
        // Returning both processor and memory to none closes even if disk is still elevated.
        assert_eq!(
            decide_host_pressure(
                &stuck,
                &pressure(
                    PressureLevel::None,
                    PressureLevel::None,
                    PressureLevel::Elevated
                ),
                None,
                later,
            ),
            HostPressureAction::CommitRecovered
        );
    }

    #[test]
    fn tracker_preserves_streak_across_brief_disconnect_and_drops_across_long_gap() {
        let t0 = ts("2030-01-06T09:00:00Z");
        let mut tracker = PressureTracker::default();
        let cpu_severe = pressure(
            PressureLevel::Severe,
            PressureLevel::None,
            PressureLevel::None,
        );

        tracker.observe(cpu_severe.clone(), t0);
        assert_eq!(tracker.severe_since, Some(t0));

        // Brief disconnect preserves streak start.
        tracker.connection_lost(t0 + SignedDuration::from_secs(30));
        tracker.observe(cpu_severe.clone(), t0 + SignedDuration::from_secs(45));
        assert_eq!(tracker.severe_since, Some(t0));

        // Disconnect longer than sustained window resets streak start.
        let lost = t0 + SignedDuration::from_mins(1);
        let returned = lost + HOST_PRESSURE_SUSTAINED + SignedDuration::from_secs(10);
        tracker.connection_lost(lost);
        tracker.observe(cpu_severe, returned);
        assert_eq!(tracker.severe_since, Some(returned));
    }

    #[test]
    fn events_status_json_reports_healthy_stalled_and_recovered_without_mutating_home()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let home = Home::at_user_home(dir.path().to_path_buf());

        let initial = host_pressure_events_status_json(&home);
        assert_eq!(initial["standing"], "healthy");
        assert!(initial["latest_stall"].is_null());
        assert!(!home.machine_id_file().exists());
        assert!(!home.state_db_file().exists());

        std::fs::create_dir_all(home.state_dir())?;
        let state = RunnerState::new(&home);
        let t0 = ts("2030-01-06T09:00:00Z");
        let t1 = t0 + HOST_PRESSURE_SUSTAINED;
        let cpu_severe = pressure(
            PressureLevel::Severe,
            PressureLevel::None,
            PressureLevel::None,
        );
        let outcome = apply_host_pressure(
            &home,
            &state,
            &cpu_severe,
            Some(t0),
            t1,
            AnnouncePolicy::DeferToWake,
        )
        .unwrap();
        let ObserveOutcome::Committed { occurrence_id } = outcome else {
            return Err("expected committed host pressure stall".into());
        };

        let stalled = host_pressure_events_status_json(&home);
        assert_eq!(stalled["standing"], "stalled");
        assert_eq!(stalled["latest_stall"]["occurrence_id"], occurrence_id);
        assert_eq!(stalled["latest_stall"]["open"], true);
        assert_eq!(stalled["latest_stall"]["strains"], json!(["processor"]));

        let calm = pressure(
            PressureLevel::None,
            PressureLevel::None,
            PressureLevel::None,
        );
        let _ = apply_host_pressure(
            &home,
            &state,
            &calm,
            None,
            t1 + SignedDuration::from_mins(1),
            AnnouncePolicy::DeferToWake,
        )
        .unwrap();

        let recovered = host_pressure_events_status_json(&home);
        assert_eq!(recovered["standing"], "healthy");
        assert_eq!(recovered["latest_stall"]["occurrence_id"], occurrence_id);
        assert_eq!(recovered["latest_stall"]["open"], false);
        Ok(())
    }
}
