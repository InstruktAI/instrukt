//! Task timing (`task-timing`, "Task and schedule"): what a cron
//! expression means, which occurrence is due at a wake-up, and the
//! missed-run decision.
//!
//! Cron has five fields in the machine's local time zone with its
//! daylight-saving rules: minute (0–59), hour (0–23), day of month (1–31),
//! month (1–12 or `JAN`–`DEC`), day of week (0–7, 0 and 7 Sunday, or
//! `SUN`–`SAT`). Each field is `*` or a comma list of values, ranges
//! `a-b`, and steps `*/n`, `a-b/n` or `a/n`. When both day fields are
//! restricted, a day matching either one matches, as in cron.
//!
//! An occurrence is on time at a wake-up when it fell within the minute
//! before it; an earlier one not fired is missed. The window considered
//! starts after the occurrence the task last fired, or after the previous
//! wake-up when it never fired; it reaches back at most one year.

use jiff::Timestamp;
use jiff::tz::TimeZone;

pub use instrukt_core::cron::{CronError, CronSpec, LOOKBACK, ON_TIME, latest_due};

use crate::interfaces::{CatchUp, CronExpr, TaskSchedule, TaskTiming};

/// Local-time nightly schedule for product feedback curation.
pub const FEEDBACK_CURATION_CRON: &str = "15 3 * * *";

/// The timing decision for one task at one wake-up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Fire this occurrence; `catch_up` when it was missed.
    Fire {
        occurrence: Timestamp,
        catch_up: bool,
    },
    /// Nothing is due.
    NotDue,
    /// The last firing has no recorded outcome; it is not fired again.
    InFlight,
}

/// Decides `timing` at the wake-up `now`, the previous wake-up having been
/// at `previous_wake`.
pub fn decide(
    timing: &TaskTiming,
    previous_wake: Option<Timestamp>,
    now: Timestamp,
    tz: &TimeZone,
) -> Decision {
    if timing.outstanding.is_some()
        || timing
            .last_fired
            .as_ref()
            .is_some_and(|firing| firing.outcome.is_none())
    {
        return Decision::InFlight;
    }
    let occurrence = match &timing.schedule {
        None => {
            if timing.last_fired.is_some() {
                return Decision::NotDue;
            }
            return Decision::Fire {
                occurrence: now,
                catch_up: false,
            };
        }
        Some(TaskSchedule::At(at)) => {
            if timing.last_fired.is_some() || *at > now {
                return Decision::NotDue;
            }
            *at
        }
        Some(TaskSchedule::Cron(expr)) => {
            let Ok(spec) = CronSpec::parse(expr.as_str()) else {
                return Decision::NotDue;
            };
            let previous = timing
                .last_fired
                .as_ref()
                .map(|firing| firing.occurrence)
                .or(previous_wake);
            match latest_due(&spec, previous, now, tz) {
                Some(occurrence) => occurrence,
                None => return Decision::NotDue,
            }
        }
    };
    let on_time = now.duration_since(occurrence) < ON_TIME;
    match (on_time, timing.catch_up) {
        (true, _) => Decision::Fire {
            occurrence,
            catch_up: false,
        },
        (false, CatchUp::Once) => Decision::Fire {
            occurrence,
            catch_up: true,
        },
        (false, CatchUp::Skip) => Decision::NotDue,
    }
}

/// Whether nightly product feedback curation ([`FEEDBACK_CURATION_CRON`]) is
/// due at `now`, given `previous_wake` read before recording this wake.
pub fn feedback_due(
    previous_wake: Option<Timestamp>,
    now: Timestamp,
    tz: &TimeZone,
) -> Option<Timestamp> {
    let spec = CronSpec::parse(FEEDBACK_CURATION_CRON).ok()?;
    latest_due(&spec, previous_wake, now, tz)
}

/// Whether a company scheduled procedure with five-field cron `schedule` and
/// `catch_up` is due at `now` in `tz`, given `previous_wake` read before
/// recording this wake. Returns `Some((occurrence, is_catch_up))` when due.
pub fn company_procedure_due(
    schedule: &str,
    catch_up: CatchUp,
    previous_wake: Option<Timestamp>,
    now: Timestamp,
    tz: &TimeZone,
) -> Option<(Timestamp, bool)> {
    let spec = CronSpec::parse(schedule).ok()?;
    let occurrence = latest_due(&spec, previous_wake, now, tz)?;
    let on_time = now.duration_since(occurrence) < ON_TIME;
    match (on_time, catch_up) {
        (true, _) => Some((occurrence, false)),
        (false, CatchUp::Once) => Some((occurrence, true)),
        (false, CatchUp::Skip) => None,
    }
}

impl CronExpr {
    /// The expression's meaning.
    pub fn spec(&self) -> Result<CronSpec, CronError> {
        CronSpec::parse(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interfaces::{Firing, OutstandingTaskRun, TaskOutcome, TaskPreparerStatus};
    use instrukt_core::ids::{RoleName, TodoId};

    fn utc() -> TimeZone {
        TimeZone::UTC
    }

    fn ts(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn todo_id() -> TodoId {
        TodoId::parse("0123456789abcdef0123456789abcdef").unwrap()
    }

    fn cron(expr: &str, catch_up: CatchUp, last: Option<&str>) -> TaskTiming {
        TaskTiming {
            todo_id: todo_id(),
            schedule: Some(TaskSchedule::parse(&format!("cron:{expr}")).unwrap()),
            catch_up,
            last_fired: last.map(|occ| Firing {
                occurrence: ts(occ),
                started: ts(occ),
                session: None,
                outcome: Some(TaskOutcome::Success),
            }),
            outstanding: None,
            preparer: TaskPreparerStatus::Missing {
                reason: "unit test".into(),
            },
        }
    }

    #[test]
    fn first_feedback_wake_uses_current_minute() {
        assert_eq!(
            feedback_due(None, ts("2030-01-06T03:15:00Z"), &utc()),
            Some(ts("2030-01-06T03:15:00Z"))
        );
        assert_eq!(
            feedback_due(None, ts("2030-01-06T03:15:59Z"), &utc()),
            Some(ts("2030-01-06T03:15:00Z"))
        );
        assert_eq!(feedback_due(None, ts("2030-01-06T03:16:00Z"), &utc()), None);
        assert_eq!(feedback_due(None, ts("2030-01-06T03:14:59Z"), &utc()), None);
    }

    #[test]
    fn missed_feedback_wakes_select_latest() {
        let prev = Some(ts("2030-01-05T12:00:00Z"));
        assert_eq!(
            feedback_due(prev, ts("2030-01-08T10:00:00Z"), &utc()),
            Some(ts("2030-01-08T03:15:00Z"))
        );
    }

    #[test]
    fn repeated_wake_does_not_repeat_feedback() {
        let first = ts("2030-01-06T03:15:10Z");
        assert_eq!(
            feedback_due(Some(ts("2030-01-06T03:14:00Z")), first, &utc()),
            Some(ts("2030-01-06T03:15:00Z"))
        );
        assert_eq!(
            feedback_due(Some(first), ts("2030-01-06T03:15:45Z"), &utc()),
            None
        );
        assert_eq!(
            feedback_due(Some(first), ts("2030-01-06T03:16:10Z"), &utc()),
            None
        );
    }

    #[test]
    fn a_company_schedule_looks_back_to_an_earlier_wake_up_only() {
        let nightly = "0 3 * * *";
        let due = |previous: Option<&str>, now: &str, catch_up| {
            company_procedure_due(nightly, catch_up, previous.map(ts), ts(now), &utc())
        };
        // Without an earlier wake-up only the current minute counts.
        assert_eq!(due(None, "2030-01-06T03:01:00Z", CatchUp::Once), None);
        assert_eq!(
            due(None, "2030-01-06T03:00:59Z", CatchUp::Once),
            Some((ts("2030-01-06T03:00:00Z"), false))
        );
        let earlier = Some("2030-01-04T12:00:00Z");
        assert_eq!(
            due(earlier, "2030-01-06T12:00:00Z", CatchUp::Once),
            Some((ts("2030-01-06T03:00:00Z"), true))
        );
        assert_eq!(due(earlier, "2030-01-06T12:00:00Z", CatchUp::Skip), None);
    }

    #[test]
    fn a_step_past_the_field_selects_its_start_only() {
        let spec = CronSpec::parse("1/4294967295 * * * *").unwrap();
        assert!(spec.matches(ts("2026-01-05T09:01:00Z"), &utc()));
        assert!(!spec.matches(ts("2026-01-05T09:02:00Z"), &utc()));
        assert_eq!(
            TaskSchedule::parse("cron:*/4294967295 * * * *").map(|_| ()),
            Ok(())
        );
    }

    #[test]
    fn fields_select_values_ranges_steps_and_names() {
        let spec = CronSpec::parse("*/15 9-17 * JAN,jul MON-FRI").unwrap();
        assert!(spec.matches(ts("2026-01-05T09:45:00Z"), &utc()));
        assert!(!spec.matches(ts("2026-01-05T09:44:00Z"), &utc()));
        assert!(
            !spec.matches(ts("2026-01-04T09:45:00Z"), &utc()),
            "a Sunday"
        );
        assert!(
            !spec.matches(ts("2026-02-02T09:45:00Z"), &utc()),
            "February"
        );
        assert!(
            CronSpec::parse("0 0 * * 7")
                .unwrap()
                .matches(ts("2026-01-04T00:00:00Z"), &utc())
        );
        for bad in [
            "60 * * * *",
            "* 24 * * *",
            "* * 0 * *",
            "*/0 * * * *",
            "1/4294967296 * * * *",
            "5-1 * * * *",
            "* * * FOO *",
            "* * * *",
        ] {
            assert!(CronSpec::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn both_restricted_day_fields_match_either_day() {
        let spec = CronSpec::parse("0 12 1 * MON").unwrap();
        assert!(
            spec.matches(ts("2026-01-01T12:00:00Z"), &utc()),
            "the 1st, a Thursday"
        );
        assert!(spec.matches(ts("2026-01-05T12:00:00Z"), &utc()), "a Monday");
        assert!(!spec.matches(ts("2026-01-06T12:00:00Z"), &utc()));
    }

    #[test]
    fn local_time_follows_the_zone_and_its_daylight_saving() {
        let amsterdam = TimeZone::get("Europe/Amsterdam").unwrap();
        let spec = CronSpec::parse("0 9 * * *").unwrap();
        assert!(
            spec.matches(ts("2026-01-05T08:00:00Z"), &amsterdam),
            "winter: UTC+1"
        );
        assert!(
            spec.matches(ts("2026-07-06T07:00:00Z"), &amsterdam),
            "summer: UTC+2"
        );
    }

    #[test]
    fn an_occurrence_at_this_wake_up_fires_on_time() {
        let timing = cron("0 * * * *", CatchUp::Skip, Some("2026-01-05T09:00:00Z"));
        assert_eq!(
            decide(
                &timing,
                Some(ts("2026-01-05T09:59:10Z")),
                ts("2026-01-05T10:00:10Z"),
                &utc()
            ),
            Decision::Fire {
                occurrence: ts("2026-01-05T10:00:00Z"),
                catch_up: false
            }
        );
    }

    #[test]
    fn missed_occurrences_catch_up_once_or_are_skipped() {
        let now = ts("2026-01-05T14:30:00Z");
        let once = cron("0 * * * *", CatchUp::Once, Some("2026-01-05T09:00:00Z"));
        assert_eq!(
            decide(&once, None, now, &utc()),
            Decision::Fire {
                occurrence: ts("2026-01-05T14:00:00Z"),
                catch_up: true
            }
        );
        let skip = cron("0 * * * *", CatchUp::Skip, Some("2026-01-05T09:00:00Z"));
        assert_eq!(decide(&skip, None, now, &utc()), Decision::NotDue);
        let caught_up = cron("0 * * * *", CatchUp::Once, Some("2026-01-05T14:00:00Z"));
        assert_eq!(decide(&caught_up, Some(now), now, &utc()), Decision::NotDue);
    }

    #[test]
    fn a_task_that_never_fired_looks_back_to_the_previous_wake_up_only() {
        let timing = cron("0 * * * *", CatchUp::Once, None);
        let now = ts("2026-01-05T14:30:00Z");
        assert_eq!(decide(&timing, None, now, &utc()), Decision::NotDue);
        assert_eq!(
            decide(&timing, Some(ts("2026-01-05T14:20:00Z")), now, &utc()),
            Decision::NotDue
        );
        assert_eq!(
            decide(&timing, Some(ts("2026-01-05T12:20:00Z")), now, &utc()),
            Decision::Fire {
                occurrence: ts("2026-01-05T14:00:00Z"),
                catch_up: true
            }
        );
    }

    #[test]
    fn a_one_off_fires_once_when_its_time_has_come() {
        let at = |catch_up, fired: bool| TaskTiming {
            todo_id: todo_id(),
            schedule: Some(TaskSchedule::At(ts("2026-01-05T10:00:30Z"))),
            catch_up,
            last_fired: fired.then(|| Firing {
                occurrence: ts("2026-01-05T10:00:30Z"),
                started: ts("2026-01-05T10:01:00Z"),
                session: None,
                outcome: Some(TaskOutcome::Error { reason: None }),
            }),
            outstanding: None,
            preparer: TaskPreparerStatus::Missing {
                reason: "unit test".into(),
            },
        };
        assert_eq!(
            decide(
                &at(CatchUp::Skip, false),
                None,
                ts("2026-01-05T10:00:00Z"),
                &utc()
            ),
            Decision::NotDue
        );
        assert_eq!(
            decide(
                &at(CatchUp::Skip, false),
                None,
                ts("2026-01-05T10:01:05Z"),
                &utc()
            ),
            Decision::Fire {
                occurrence: ts("2026-01-05T10:00:30Z"),
                catch_up: false
            }
        );
        assert_eq!(
            decide(
                &at(CatchUp::Skip, false),
                None,
                ts("2026-01-06T00:00:00Z"),
                &utc()
            ),
            Decision::NotDue
        );
        assert!(matches!(
            decide(
                &at(CatchUp::Once, false),
                None,
                ts("2026-01-06T00:00:00Z"),
                &utc()
            ),
            Decision::Fire { catch_up: true, .. }
        ));
        assert_eq!(
            decide(
                &at(CatchUp::Once, true),
                None,
                ts("2026-01-06T00:00:00Z"),
                &utc()
            ),
            Decision::NotDue
        );
    }

    #[test]
    fn a_firing_without_an_outcome_is_in_flight() {
        let mut timing = cron("* * * * *", CatchUp::Once, Some("2026-01-05T10:00:00Z"));
        if let Some(firing) = timing.last_fired.as_mut() {
            firing.outcome = None;
        }
        assert_eq!(
            decide(&timing, None, ts("2026-01-05T10:05:00Z"), &utc()),
            Decision::InFlight
        );
    }

    fn unscheduled_timing() -> TaskTiming {
        TaskTiming {
            todo_id: todo_id(),
            schedule: None,
            catch_up: CatchUp::Skip,
            last_fired: None,
            outstanding: None,
            preparer: TaskPreparerStatus::Missing {
                reason: "unit test".into(),
            },
        }
    }

    #[test]
    fn an_unscheduled_task_fires_once_at_first_eligible_instant_ignoring_previous_wake() {
        let now = ts("2026-01-05T14:30:15Z");
        let timing = unscheduled_timing();
        assert_eq!(
            decide(&timing, Some(ts("2026-01-05T14:29:00Z")), now, &utc()),
            Decision::Fire {
                occurrence: now,
                catch_up: false,
            }
        );
    }

    #[test]
    fn an_outstanding_task_reservation_reports_in_flight() {
        let now = ts("2026-01-05T14:30:15Z");
        let mut timing = unscheduled_timing();
        timing.outstanding = Some(OutstandingTaskRun {
            occurrence: now,
            semantic_key: "instrukt:task:demo/id:2026-01-05T14%3A30%3A15Z".into(),
            session: None,
            role: RoleName::parse("task-preparer").unwrap(),
            authorization: crate::interfaces::TaskRunAuthorization::Authorized {
                plan: crate::interfaces::AuthorizedTaskPlan {
                    digest: "sha256:plan".into(),
                    sequence: 1,
                },
                timing_basis: crate::interfaces::TaskTimingBasis::Unscheduled,
            },
        });
        assert_eq!(
            decide(&timing, None, ts("2026-01-05T15:00:00Z"), &utc()),
            Decision::InFlight
        );
    }

    #[test]
    fn a_completed_unscheduled_task_reports_not_due() {
        let now = ts("2026-01-05T14:30:15Z");
        let mut timing = unscheduled_timing();
        timing.last_fired = Some(Firing {
            occurrence: now,
            started: now,
            session: None,
            outcome: Some(TaskOutcome::Success),
        });
        assert_eq!(
            decide(&timing, None, ts("2026-01-05T15:00:00Z"), &utc()),
            Decision::NotDue
        );
    }
}
