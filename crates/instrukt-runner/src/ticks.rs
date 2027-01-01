//! Wake-up accounting (`task-timing`, "Wake-up installation and
//! visibility"): the last wake-up is the state database's one `wakeups`
//! row, and status warns when none arrived for five minutes.

use std::time::Duration;

use instrukt_core::state_db::rusqlite::{OptionalExtension, params};
use jiff::{SignedDuration, Timestamp};
use serde::Serialize;

use crate::role_choices::RoleChoices;
use crate::state::{self, RunnerState, StateError};

/// No wake-up for this long is worth a warning.
pub const STALE_AFTER: SignedDuration = SignedDuration::from_mins(5);

/// What `instrukt ticks status` reports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TicksStatus {
    /// The last recorded wake-up; `None` when none was ever recorded.
    pub last_wakeup: Option<Timestamp>,
    /// No wake-up arrived within [`STALE_AFTER`] of `now`.
    pub stale: bool,
}

/// The last recorded wake-up.
pub fn last_wakeup(state: &RunnerState) -> Result<Option<Timestamp>, StateError> {
    let last = state.read(|conn, path| {
        let text: Option<String> = conn
            .query_row("SELECT last_at FROM wakeups", [], |row| row.get(0))
            .optional()
            .map_err(state::sql(path))?;
        text.map(|text| {
            text.parse::<Timestamp>()
                .map_err(|e| state::invalid(path, e))
        })
        .transpose()
    })?;
    Ok(last.flatten())
}

/// Records a wake-up at `now`, leaving the rest of the row as it is.
pub fn record_wakeup(state: &RunnerState, now: Timestamp) -> Result<(), StateError> {
    record_wakeup_with_events(state, now, &[], None, None).map(|_| ())
}

/// Records a wake-up at `now` and appends every event in `envelopes` to the
/// local event log inside the same write transaction, with one more for each
/// role whose choices differ from those `choices` finds recorded, and one for
/// each of `accounts` whose quota ran out or came back by itself. Returns the
/// number of newly appended events.
pub(crate) fn record_wakeup_with_events(
    state: &RunnerState,
    now: Timestamp,
    envelopes: &[crate::events::EventEnvelope],
    choices: Option<&RoleChoices>,
    accounts: Option<&crate::agents::Accounts>,
) -> Result<usize, StateError> {
    state.write(|tx| {
        let path = state::db_path(tx);
        let earlier: Option<Option<String>> = tx
            .query_row("SELECT role_choices FROM wakeups", [], |row| row.get(0))
            .optional()
            .map_err(state::sql(&path))?;
        let changes = choices
            .map(|choices| choices.changes(earlier.as_ref().map(Option::as_deref), now))
            .transpose()
            .map_err(|error| state::invalid(&path, error))?
            .unwrap_or_default();
        let at = now.to_string();
        if earlier.is_some() {
            tx.execute(
                "UPDATE wakeups SET last_at=?1, role_choices=coalesce(?2, role_choices)",
                params![at, changes.record],
            )
        } else {
            tx.execute(
                "INSERT INTO wakeups (last_at, role_choices) VALUES (?1, ?2)",
                params![at, changes.record],
            )
        }
        .map_err(state::sql(&path))?;
        let mut appended = 0usize;
        for envelope in envelopes.iter().chain(&changes.envelopes) {
            if crate::event_log::record_on(tx, envelope, crate::transport::EventScope::Local, now)?
                == crate::events::AppendOutcome::Appended
            {
                appended += 1;
            }
        }
        if let Some(accounts) = accounts {
            appended += accounts.settle(tx, now)?;
        }
        Ok(appended)
    })
}

/// The last completed safety sweep (`wakeups.last_sweep_at`).
pub fn last_sweep(state: &RunnerState) -> Result<Option<Timestamp>, StateError> {
    let last = state.read(|conn, path| {
        let text: Option<String> = conn
            .query_row("SELECT last_sweep_at FROM wakeups", [], |row| row.get(0))
            .optional()
            .map_err(state::sql(path))?
            .flatten();
        text.map(|text| {
            text.parse::<Timestamp>()
                .map_err(|e| state::invalid(path, e))
        })
        .transpose()
    })?;
    Ok(last.flatten())
}

/// Records a completed safety sweep at `at`, leaving the rest of the row as
/// it is.
pub fn record_sweep(state: &RunnerState, at: Timestamp) -> Result<(), StateError> {
    state.write(|tx| {
        let path = state::db_path(tx);
        let at = at.to_string();
        let updated = tx
            .execute("UPDATE wakeups SET last_sweep_at=?1", [&at])
            .map_err(state::sql(&path))?;
        if updated == 0 {
            tx.execute(
                "INSERT INTO wakeups (last_at, last_sweep_at) VALUES (?1, ?1)",
                [&at],
            )
            .map_err(state::sql(&path))?;
        }
        Ok(())
    })
}

/// The last confirmed ad hoc turn-ending coverage boundary
/// (`wakeups.adhoc_turns_at`).
pub fn adhoc_turns_at(state: &RunnerState) -> Result<Option<Timestamp>, StateError> {
    let last = state.read(|conn, path| {
        let text: Option<String> = conn
            .query_row("SELECT adhoc_turns_at FROM wakeups", [], |row| row.get(0))
            .optional()
            .map_err(state::sql(path))?
            .flatten();
        text.map(|text| {
            text.parse::<Timestamp>()
                .map_err(|e| state::invalid(path, e))
        })
        .transpose()
    })?;
    Ok(last.flatten())
}

/// Returns the recorded ad hoc turn-ending coverage boundary, initializing it
/// to `now` when absent so pre-existing historical turns are excluded on first
/// cutover.
pub fn init_adhoc_turns_at(state: &RunnerState, now: Timestamp) -> Result<Timestamp, StateError> {
    state.write(|tx| {
        let path = state::db_path(tx);
        let existing: Option<Option<String>> = tx
            .query_row("SELECT adhoc_turns_at FROM wakeups", [], |row| row.get(0))
            .optional()
            .map_err(state::sql(&path))?;
        match existing {
            Some(Some(text)) => text
                .parse::<Timestamp>()
                .map_err(|e| state::invalid(&path, e)),
            Some(None) => {
                let at = now.to_string();
                tx.execute("UPDATE wakeups SET adhoc_turns_at=?1", [&at])
                    .map_err(state::sql(&path))?;
                Ok(now)
            }
            None => {
                let at = now.to_string();
                tx.execute(
                    "INSERT INTO wakeups (last_at, adhoc_turns_at) VALUES (?1, ?1)",
                    [&at],
                )
                .map_err(state::sql(&path))?;
                Ok(now)
            }
        }
    })
}

/// Monotonically advances the confirmed ad hoc turn-ending coverage boundary
/// (`wakeups.adhoc_turns_at`) to `at`, preserving every other column.
pub fn record_adhoc_turns_at(state: &RunnerState, at: Timestamp) -> Result<(), StateError> {
    state.write(|tx| {
        let path = state::db_path(tx);
        let existing: Option<Option<String>> = tx
            .query_row("SELECT adhoc_turns_at FROM wakeups", [], |row| row.get(0))
            .optional()
            .map_err(state::sql(&path))?;
        match existing {
            Some(Some(text)) => {
                let current = text
                    .parse::<Timestamp>()
                    .map_err(|e| state::invalid(&path, e))?;
                if at > current {
                    tx.execute("UPDATE wakeups SET adhoc_turns_at=?1", [at.to_string()])
                        .map_err(state::sql(&path))?;
                }
            }
            Some(None) => {
                tx.execute("UPDATE wakeups SET adhoc_turns_at=?1", [at.to_string()])
                    .map_err(state::sql(&path))?;
            }
            None => {
                let text = at.to_string();
                tx.execute(
                    "INSERT INTO wakeups (last_at, adhoc_turns_at) VALUES (?1, ?1)",
                    [&text],
                )
                .map_err(state::sql(&path))?;
            }
        }
        Ok(())
    })
}

/// Whether a safety sweep is due at `now` for `cadence` (`runner.sweep`).
///
/// True on runner service startup, when no sweep has ever been recorded, or
/// once `cadence` has elapsed since `last_sweep`.
pub fn sweep_due(
    last_sweep: Option<Timestamp>,
    now: Timestamp,
    cadence: Duration,
    service_start: bool,
) -> bool {
    if service_start {
        return true;
    }
    let Some(last) = last_sweep else {
        return true;
    };
    let required = SignedDuration::try_from(cadence).unwrap_or(SignedDuration::MAX);
    now.duration_since(last) >= required
}

/// The status at `now` given the last wake-up.
pub fn status(last_wakeup: Option<Timestamp>, now: Timestamp) -> TicksStatus {
    TicksStatus {
        last_wakeup,
        stale: last_wakeup.is_none_or(|last| now.duration_since(last) > STALE_AFTER),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use instrukt_core::home::Home;

    fn ts(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    #[test]
    fn a_wake_up_older_than_five_minutes_is_stale() {
        let now = ts("2026-01-05T10:00:00Z");
        assert!(!status(Some(ts("2026-01-05T09:55:00Z")), now).stale);
        assert!(status(Some(ts("2026-01-05T09:54:59Z")), now).stale);
        assert!(status(None, now).stale);
    }

    #[test]
    fn sweep_due_on_service_start() {
        let last = ts("2030-01-10T12:00:00Z");
        assert!(sweep_due(
            Some(last),
            last,
            Duration::from_secs(30 * 60),
            true
        ));
    }

    #[test]
    fn sweep_due_when_no_prior_sweep_recorded() {
        let now = ts("2030-01-10T12:00:00Z");
        assert!(sweep_due(None, now, Duration::from_secs(30 * 60), false));
    }

    #[test]
    fn sweep_not_due_before_cadence_elapses() {
        let last = ts("2030-01-10T12:00:00Z");
        assert!(!sweep_due(
            Some(last),
            ts("2030-01-10T12:29:59Z"),
            Duration::from_secs(30 * 60),
            false
        ));
    }

    #[test]
    fn sweep_due_at_cadence_boundary() {
        let last = ts("2030-01-10T12:00:00Z");
        assert!(sweep_due(
            Some(last),
            ts("2030-01-10T12:30:00Z"),
            Duration::from_secs(30 * 60),
            false
        ));
    }

    #[test]
    fn record_wakeup_and_record_sweep_preserve_each_other() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = tempfile::tempdir()?;
        let home = Home::at_user_home(dir.path().to_path_buf());
        let state = RunnerState::new(&home);
        let t0 = ts("2030-01-10T12:00:00Z");
        let t1 = ts("2030-01-10T12:01:00Z");
        let t2 = ts("2030-01-10T12:30:00Z");

        record_wakeup(&state, t0)?;
        assert_eq!(last_wakeup(&state)?, Some(t0));
        assert_eq!(last_sweep(&state)?, None);

        record_sweep(&state, t0)?;
        assert_eq!(last_wakeup(&state)?, Some(t0));
        assert_eq!(last_sweep(&state)?, Some(t0));

        record_wakeup(&state, t1)?;
        assert_eq!(last_wakeup(&state)?, Some(t1));
        assert_eq!(last_sweep(&state)?, Some(t0));

        record_sweep(&state, t2)?;
        assert_eq!(last_wakeup(&state)?, Some(t1));
        assert_eq!(last_sweep(&state)?, Some(t2));
        Ok(())
    }

    #[test]
    fn adhoc_turns_at_initializes_advances_monotonically_and_preserves_other_columns()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let home = Home::at_user_home(dir.path().to_path_buf());
        let state = RunnerState::new(&home);
        let t0 = ts("2030-01-10T12:00:00Z");
        let t1 = ts("2030-01-10T12:05:00Z");
        let t2 = ts("2030-01-10T12:02:00Z");

        assert_eq!(adhoc_turns_at(&state)?, None);
        assert_eq!(init_adhoc_turns_at(&state, t0)?, t0);
        assert_eq!(adhoc_turns_at(&state)?, Some(t0));
        // Second init keeps the established boundary.
        assert_eq!(init_adhoc_turns_at(&state, t1)?, t0);

        record_adhoc_turns_at(&state, t1)?;
        assert_eq!(adhoc_turns_at(&state)?, Some(t1));
        // Earlier timestamps never regress the coverage floor.
        record_adhoc_turns_at(&state, t2)?;
        assert_eq!(adhoc_turns_at(&state)?, Some(t1));

        // Recording a wakeup preserves adhoc_turns_at.
        record_wakeup(&state, t1)?;
        assert_eq!(adhoc_turns_at(&state)?, Some(t1));
        Ok(())
    }
}
