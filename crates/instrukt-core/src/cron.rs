//! Shared five-field cron grammar, timezone validation, and missed-run
//! catch-up policy (`project/instrukt/spec/feature/runner/task-timing`).
//!
//! Cron has five fields in a resolved IANA time zone with its daylight-saving
//! rules: minute (0–59), hour (0–23), day of month (1–31), month (1–12 or
//! `JAN`–`DEC`), day of week (0–7, 0 and 7 Sunday, or `SUN`–`SAT`). Each
//! field is `*` or a comma list of values, ranges `a-b`, and steps `*/n`,
//! `a-b/n` or `a/n`. When both day fields are restricted, a day matching
//! either one matches, as in cron.

use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

/// How far back an occurrence can be missed and still be considered.
pub const LOOKBACK: SignedDuration = SignedDuration::from_hours(366 * 24);

/// One wake-up's interval: an occurrence this recent is on time.
pub const ON_TIME: SignedDuration = SignedDuration::from_secs(60);

/// A cron field that does not parse or lies outside its range.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("cron field `{field}` is invalid: {reason}")]
pub struct CronError {
    pub field: String,
    pub reason: &'static str,
}

/// A missed-run catch-up policy (`once` by default).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CatchUp {
    /// Missed occurrences result in at most one catch-up run.
    #[default]
    Once,
    /// Missed occurrences are skipped.
    Skip,
}

impl CatchUp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::Skip => "skip",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "once" => Some(Self::Once),
            "skip" => Some(Self::Skip),
            _ => None,
        }
    }
}

impl std::fmt::Display for CatchUp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Validates and parses an IANA timezone identifier (such as `Europe/Lisbon`
/// or `UTC`). Rejects blank text, leading/trailing whitespace, or any name
/// unknown to the IANA timezone database.
pub fn parse_iana_timezone(name: &str) -> Result<TimeZone, String> {
    if name.is_empty() || name.trim() != name {
        return Err(
            "expected a non-blank IANA timezone identifier (for example `Europe/Lisbon`)"
                .to_owned(),
        );
    }
    TimeZone::get(name).map_err(|_| {
        format!("unrecognized IANA timezone `{name}`; use an IANA identifier such as `Europe/Lisbon` or `UTC`")
    })
}

/// Validates a five-field cron expression and normalizes whitespace between
/// fields to single spaces.
pub fn normalize_cron_expr(expr: &str) -> Result<String, CronError> {
    let parts: Vec<&str> = expr.split_whitespace().collect();
    if parts.len() != 5 {
        return Err(CronError {
            field: expr.to_owned(),
            reason: "expected five fields",
        });
    }
    for part in &parts {
        if !part
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '*' | ',' | '-' | '/'))
        {
            return Err(CronError {
                field: (*part).to_owned(),
                reason: "contains invalid character",
            });
        }
    }
    let normalized = parts.join(" ");
    CronSpec::parse(&normalized)?;
    Ok(normalized)
}

/// The parsed meaning of a five-field cron expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronSpec {
    minutes: u64,
    hours: u64,
    days: u64,
    months: u64,
    weekdays: u64,
    days_restricted: bool,
    weekdays_restricted: bool,
}

const MONTHS: [&str; 12] = [
    "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
];
const WEEKDAYS: [&str; 7] = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];

impl CronSpec {
    /// Parses five whitespace-separated fields.
    pub fn parse(expr: &str) -> Result<Self, CronError> {
        let fields: Vec<&str> = expr.split_whitespace().collect();
        let [minute, hour, day, month, weekday] = fields.as_slice() else {
            return Err(CronError {
                field: expr.to_owned(),
                reason: "expected five fields",
            });
        };
        let mut weekdays = field(weekday, 0, 7, &WEEKDAYS, 0)?;
        if weekdays & (1 << 7) != 0 {
            weekdays = (weekdays & !(1 << 7)) | 1;
        }
        Ok(Self {
            minutes: field(minute, 0, 59, &[], 0)?,
            hours: field(hour, 0, 23, &[], 0)?,
            days: field(day, 1, 31, &[], 0)?,
            months: field(month, 1, 12, &MONTHS, 1)?,
            weekdays,
            days_restricted: !day.starts_with('*'),
            weekdays_restricted: !weekday.starts_with('*'),
        })
    }

    /// Whether the minute starting at `at`, read in `tz`, is an occurrence.
    pub fn matches(&self, at: Timestamp, tz: &TimeZone) -> bool {
        let local = at.to_zoned_datetime(tz.clone());
        let bit = |set: u64, value: i64| {
            u64::try_from(value).is_ok_and(|v| v < 64 && set & (1 << v) != 0)
        };
        let day = bit(self.days, i64::from(local.day()));
        let weekday = bit(
            self.weekdays,
            i64::from(local.weekday().to_sunday_zero_offset()),
        );
        let day_matches = match (self.days_restricted, self.weekdays_restricted) {
            (true, true) => day || weekday,
            _ => day && weekday,
        };
        bit(self.minutes, i64::from(local.minute()))
            && bit(self.hours, i64::from(local.hour()))
            && bit(self.months, i64::from(local.month()))
            && day_matches
    }

    /// The latest occurrence in `(after, until]`, minute-aligned.
    pub fn latest_between(
        &self,
        after: Timestamp,
        until: Timestamp,
        tz: &TimeZone,
    ) -> Option<Timestamp> {
        let floor = until.as_second() - until.as_second().rem_euclid(60);
        let mut minute = Timestamp::from_second(floor).ok()?;
        let lower = after.max(until.checked_sub(LOOKBACK).ok()?);
        while minute > lower {
            if self.matches(minute, tz) {
                return Some(minute);
            }
            minute = minute.checked_sub(SignedDuration::from_secs(60)).ok()?;
        }
        None
    }
}

/// The latest occurrence of `spec` due at `now` given `previous`.
/// When `previous` is `None` (first wake), only the on-time window
/// `(now - ON_TIME, now]` is considered.
pub fn latest_due(
    spec: &CronSpec,
    previous: Option<Timestamp>,
    now: Timestamp,
    tz: &TimeZone,
) -> Option<Timestamp> {
    let after = previous.unwrap_or_else(|| now.checked_sub(ON_TIME).unwrap_or(now));
    spec.latest_between(after, now, tz)
}

/// Parses one field into a bit set of the values it selects.
fn field(text: &str, min: u32, max: u32, names: &[&str], name_base: u32) -> Result<u64, CronError> {
    let refuse = |reason| CronError {
        field: text.to_owned(),
        reason,
    };
    let value = |part: &str| -> Result<u32, CronError> {
        let upper = part.to_ascii_uppercase();
        if let Some(index) = names.iter().position(|name| *name == upper) {
            return u32::try_from(index)
                .map(|i| i + name_base)
                .map_err(|_| refuse("unknown name"));
        }
        let number: u32 = part.parse().map_err(|_| refuse("not a number or name"))?;
        if number < min || number > max {
            return Err(refuse("out of range"));
        }
        Ok(number)
    };
    let mut set = 0u64;
    for item in text.split(',') {
        let (range, step) = match item.split_once('/') {
            Some((range, step)) => {
                let step: u32 = step.parse().map_err(|_| refuse("step is not a number"))?;
                if step == 0 {
                    return Err(refuse("step is zero"));
                }
                (range, step)
            }
            None => (item, 1),
        };
        let (from, to) = if range == "*" {
            (min, max)
        } else if let Some((a, b)) = range.split_once('-') {
            let (a, b) = (value(a)?, value(b)?);
            if a > b {
                return Err(refuse("range runs backwards"));
            }
            (a, b)
        } else {
            let a = value(range)?;
            (a, if item.contains('/') { max } else { a })
        };
        let mut v = Some(from);
        while let Some(value) = v.filter(|value| *value <= to) {
            set |= 1 << value;
            v = value.checked_add(step);
        }
    }
    Ok(set)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iana_timezone_validation_accepts_known_and_rejects_bad() {
        assert!(parse_iana_timezone("Europe/Lisbon").is_ok());
        assert!(parse_iana_timezone("UTC").is_ok());
        assert!(parse_iana_timezone("America/New_York").is_ok());
        for bad in [
            "",
            "   ",
            " Europe/Lisbon",
            "Europe/Lisbon ",
            "Mars/Olympus",
            "UTC+2",
        ] {
            assert!(parse_iana_timezone(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn normalize_cron_expr_validates_and_normalizes() {
        assert_eq!(
            normalize_cron_expr("  0   9 * *  MON-FRI ").unwrap(),
            "0 9 * * MON-FRI"
        );
        assert!(normalize_cron_expr("0 9 * *").is_err());
        assert!(normalize_cron_expr("60 9 * * *").is_err());
        assert!(normalize_cron_expr("0 9 * * * *").is_err());
    }
}
