//! The computer's thread-retention window, `runner.purge_finished_after`
//! (`project/instrukt/spec/feature/configuration/layered-configuration`;
//! `project/instrukt/spec/feature/runner/thread-retention`): `off`, or how
//! long a finished thread stays quiet before the runner purges it.

use jiff::{SignedDuration, Timestamp};
use serde_yaml_ng::Value;

use super::_error::{Finding, FindingKind};
use super::_schema::KeyFinding;

/// The global-layer key that holds the retention window.
pub const PURGE_FINISHED_AFTER_KEY: &str = "runner.purge_finished_after";

/// The value that switches thread retention off, and the key's default.
pub(super) const OFF: &str = "off";

pub(super) fn window_contract() -> String {
    format!(
        "Destructive retention of finished and quiet work uses one shared window for every dialogue category; set {WHOLE_UNIT_SPAN_GRAMMAR} within the representable time range, or off to disable purge. Native purge also requires exact current capture, extraction completion and runtime admission."
    )
}

pub(super) fn upgrade_notice() -> String {
    "archive preference retired; destructive retention remains off; explicitly configure runner.purge_finished_after with a positive duration only when capture and extraction are available"
        .to_owned()
}

/// The published grammar of the key, as a JSON Schema pattern; [`parse`]
/// reads the same grammar and adds the representability bound.
pub(super) const WINDOW_PATTERN: &str = "^(off|[1-9][0-9]*[smhdw])$";

/// What a retention window value says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetentionWindow {
    /// No thread is purged.
    Off,
    /// A finished thread quiet for at least this long is purged.
    After(SignedDuration),
}

/// Why a text is no retention window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowRefusal {
    /// Neither `off` nor a whole number from 1 followed by a unit.
    Grammar,
    /// A span longer than any two instants instrukt can tell apart.
    Unrepresentable,
}

/// Shared prose description of the whole-unit duration grammar.
pub(super) const WHOLE_UNIT_SPAN_GRAMMAR: &str =
    "a whole number from 1 followed by s, m, h, d or w";

/// Shared refusal text when a parsed duration exceeds representable range.
pub(super) const UNREPRESENTABLE_SPAN_REASON: &str = "expected a span instrukt can represent";

impl WindowRefusal {
    pub(super) fn reason(self) -> String {
        match self {
            Self::Grammar => format!("expected `off` or {WHOLE_UNIT_SPAN_GRAMMAR}"),
            Self::Unrepresentable => UNREPRESENTABLE_SPAN_REASON.into(),
        }
    }
}

/// Shared refusal for the whole-unit duration grammar shared by
/// [`WINDOW_PATTERN`] and `runner.sweep`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SpanRefusal {
    Grammar,
    Unrepresentable,
}

/// Parses a whole-unit duration span matching the shared grammar (see
/// [`WINDOW_PATTERN`]), enforcing representability as a [`SignedDuration`]
/// within [`Timestamp`] range.
pub(super) fn parse_whole_unit_span(text: &str) -> Result<SignedDuration, SpanRefusal> {
    let Some(unit) = text.chars().last() else {
        return Err(SpanRefusal::Grammar);
    };
    let digits = &text[..text.len() - unit.len_utf8()];
    let seconds_per_unit: i64 = match unit {
        's' => 1,
        'm' => 60,
        'h' => 60 * 60,
        'd' => 24 * 60 * 60,
        'w' => 7 * 24 * 60 * 60,
        _ => return Err(SpanRefusal::Grammar),
    };
    if !digits.starts_with(|c: char| ('1'..='9').contains(&c))
        || !digits.chars().all(|c| c.is_ascii_digit())
    {
        return Err(SpanRefusal::Grammar);
    }
    digits
        .parse::<i64>()
        .ok()
        .and_then(|count| count.checked_mul(seconds_per_unit))
        .map(SignedDuration::from_secs)
        .filter(|span| *span <= Timestamp::MAX.duration_since(Timestamp::MIN))
        .ok_or(SpanRefusal::Unrepresentable)
}

/// The window `text` names, or why it names none.
pub fn parse(text: &str) -> Result<RetentionWindow, WindowRefusal> {
    if text == OFF {
        return Ok(RetentionWindow::Off);
    }
    let span = parse_whole_unit_span(text).map_err(|refusal| match refusal {
        SpanRefusal::Grammar => WindowRefusal::Grammar,
        SpanRefusal::Unrepresentable => WindowRefusal::Unrepresentable,
    })?;
    Ok(RetentionWindow::After(span))
}

/// The window the global layer `value` admits: `None` when it sets none,
/// sets `off` or sets a value outside the key's shape, which is a finding
/// of its own.
pub(super) fn admitted(value: Option<&Value>) -> Option<SignedDuration> {
    let raw = value?
        .get("runner")?
        .get("purge_finished_after")?
        .as_str()?;
    match parse(raw) {
        Ok(RetentionWindow::After(span)) => Some(span),
        Ok(RetentionWindow::Off) | Err(_) => None,
    }
}

/// The finding of the window value `value` at `path`, if it is no window.
pub(super) fn check(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let refusal = match value.as_str() {
        Some(text) => parse(text).err(),
        None => Some(WindowRefusal::Grammar),
    };
    if let Some(refusal) = refusal {
        out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            refusal.reason(),
        ));
    }
}

/// Whether `finding` withholds thread retention on this computer: the
/// selected runtime cannot purge threads while a window is set. Every
/// other finding at the key is a finding of the machine layer.
pub fn withholds_thread_retention(finding: &Finding) -> bool {
    finding.key == PURGE_FINISHED_AFTER_KEY && finding.kind == FindingKind::RuntimeCapabilityMissing
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_switches_retention_off() {
        assert_eq!(parse("off"), Ok(RetentionWindow::Off));
    }

    fn after_secs(seconds: i64) -> Result<RetentionWindow, WindowRefusal> {
        Ok(RetentionWindow::After(SignedDuration::from_secs(seconds)))
    }

    #[test]
    fn one_second_is_the_minimum_retention_window() {
        assert_eq!(parse("1s"), after_secs(1));
    }

    #[test]
    fn minutes_scale_to_sixty_seconds_each() {
        assert_eq!(parse("15m"), after_secs(15 * 60));
    }

    #[test]
    fn hours_scale_to_three_thousand_six_hundred_seconds_each() {
        assert_eq!(parse("12h"), after_secs(12 * 3600));
    }

    #[test]
    fn shorter_day_window_is_accepted() {
        assert_eq!(parse("30d"), after_secs(30 * 24 * 60 * 60));
    }

    #[test]
    fn previously_admitted_ninety_day_equivalent_stays_accepted() {
        assert_eq!(parse("2160h"), after_secs(90 * 24 * 60 * 60));
    }

    #[test]
    fn weeks_longer_than_ninety_days_are_accepted() {
        assert_eq!(parse("14w"), after_secs(14 * 7 * 24 * 60 * 60));
    }

    #[test]
    fn a_zero_count_is_no_window() {
        assert_eq!(parse("0h"), Err(WindowRefusal::Grammar));
    }

    #[test]
    fn a_count_without_a_unit_is_no_window() {
        assert_eq!(parse("24"), Err(WindowRefusal::Grammar));
    }

    #[test]
    fn an_unknown_unit_is_no_window() {
        assert_eq!(parse("3y"), Err(WindowRefusal::Grammar));
    }

    #[test]
    fn a_unit_without_a_count_is_no_window() {
        assert_eq!(parse("d"), Err(WindowRefusal::Grammar));
    }

    #[test]
    fn a_span_longer_than_any_instants_apart_is_refused() {
        assert_eq!(parse("99999999w"), Err(WindowRefusal::Unrepresentable));
    }

    #[test]
    fn a_count_past_the_integer_range_is_refused() {
        assert_eq!(
            parse("99999999999999999999s"),
            Err(WindowRefusal::Unrepresentable)
        );
    }

    #[test]
    fn a_capability_finding_at_the_window_withholds_retention_and_a_shape_finding_does_not() {
        let at = |kind| Finding {
            document: "instrukt.yaml".into(),
            key: PURGE_FINISHED_AFTER_KEY.into(),
            kind,
            message: String::new(),
        };
        assert!(withholds_thread_retention(&at(
            FindingKind::RuntimeCapabilityMissing
        )));
        assert!(!withholds_thread_retention(&at(FindingKind::InvalidValue)));
    }
}
