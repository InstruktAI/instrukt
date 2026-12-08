//! Global runner safety-sweep cadence (`runner.sweep` in `~/.instrukt/instrukt.yaml`)
//! (`project/instrukt/spec/domain/configuration`,
//! `project/instrukt/spec/feature/configuration/layered-configuration`).
//!
//! Defaults to `30m` and enforces a minimum of `1m` using the published whole-unit
//! duration grammar (`[1-9][0-9]*[smhdw]`).

use std::time::Duration;

use jiff::SignedDuration;
use serde_yaml_ng::Value;

use super::_error::FindingKind;
use super::_schema::KeyFinding;

/// Global-only key naming the runner's safety-sweep cadence.
pub const RUNNER_SWEEP_KEY: &str = "runner.sweep";

/// Default `runner.sweep` text (`30m`).
pub const DEFAULT_SWEEP_TEXT: &str = "30m";

/// Default `runner.sweep` cadence (`30m`).
pub const DEFAULT_SWEEP: Duration = Duration::from_secs(30 * 60);

/// Minimum permitted `runner.sweep` cadence (`1m`).
pub const MIN_SWEEP: Duration = Duration::from_secs(60);

/// Published duration grammar as a JSON Schema pattern; [`parse`] enforces the
/// same grammar plus representability and the [`MIN_SWEEP`] lower bound.
pub(super) const SWEEP_PATTERN: &str = "^[1-9][0-9]*[smhdw]$";

/// Why a text is no valid `runner.sweep` cadence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SweepRefusal {
    /// Not a whole number from 1 followed by `s`, `m`, `h`, `d`, or `w`.
    Grammar,
    /// Below the minimum `1m` sweep cadence.
    TooShort,
    /// A span longer than instrukt can represent.
    Unrepresentable,
}

impl SweepRefusal {
    pub(super) fn reason(self) -> &'static str {
        match self {
            Self::Grammar => "expected a whole number from 1 followed by s, m, h, d or w",
            Self::TooShort => "runner.sweep must be at least 1m",
            Self::Unrepresentable => "expected a span instrukt can represent",
        }
    }
}

/// Parses a `runner.sweep` duration string, enforcing `[1-9][0-9]*[smhdw]`,
/// representability as a [`SignedDuration`], and `>= 1m`.
pub fn parse(text: &str) -> Result<Duration, SweepRefusal> {
    let Some(unit) = text.chars().last() else {
        return Err(SweepRefusal::Grammar);
    };
    let digits = &text[..text.len() - unit.len_utf8()];
    let seconds_per_unit: u64 = match unit {
        's' => 1,
        'm' => 60,
        'h' => 60 * 60,
        'd' => 24 * 60 * 60,
        'w' => 7 * 24 * 60 * 60,
        _ => return Err(SweepRefusal::Grammar),
    };
    if !digits.starts_with(|c: char| ('1'..='9').contains(&c))
        || !digits.chars().all(|c| c.is_ascii_digit())
    {
        return Err(SweepRefusal::Grammar);
    }
    let count: u64 = digits.parse().map_err(|_| SweepRefusal::Unrepresentable)?;
    let total_secs = count
        .checked_mul(seconds_per_unit)
        .ok_or(SweepRefusal::Unrepresentable)?;
    let duration = Duration::from_secs(total_secs);
    SignedDuration::try_from(duration).map_err(|_| SweepRefusal::Unrepresentable)?;
    if duration < MIN_SWEEP {
        return Err(SweepRefusal::TooShort);
    }
    Ok(duration)
}

/// Validates a `runner.sweep` value in the global layer.
pub(super) fn check(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    match value.as_str() {
        Some(text) => {
            if let Err(refusal) = parse(text) {
                out.push(KeyFinding::new(
                    path,
                    FindingKind::InvalidValue,
                    refusal.reason(),
                ));
            }
        }
        None => out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            SweepRefusal::Grammar.reason(),
        )),
    }
}

/// JSON Schema of global-only `runner.sweep`.
pub(super) fn json_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "string",
        "pattern": SWEEP_PATTERN,
        "default": DEFAULT_SWEEP_TEXT,
        "description": "Safety-sweep cadence for reading GitHub event sources when webhook deliveries are missed or no ingress is configured (minimum 1m, default 30m).",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{
        Configuration, FindingKind, GLOBAL_SCHEMA_VERSION, LayerKind, editor_schema,
        layer_json_schema,
    };
    use crate::home::Home;

    fn yaml(text: &str) -> Result<Value, serde_yaml_ng::Error> {
        serde_yaml_ng::from_str(text)
    }

    #[test]
    fn parses_valid_durations_and_rejects_short_or_malformed_values() {
        assert_eq!(parse("1m"), Ok(Duration::from_secs(60)));
        assert_eq!(parse("60s"), Ok(Duration::from_secs(60)));
        assert_eq!(parse("30m"), Ok(DEFAULT_SWEEP));
        assert_eq!(parse("2h"), Ok(Duration::from_secs(7200)));
        assert_eq!(parse("1d"), Ok(Duration::from_secs(86_400)));
        assert_eq!(parse("1w"), Ok(Duration::from_secs(604_800)));

        assert_eq!(parse("30s"), Err(SweepRefusal::TooShort));
        assert_eq!(parse("59s"), Err(SweepRefusal::TooShort));
        assert_eq!(parse("0m"), Err(SweepRefusal::Grammar));
        assert_eq!(parse("off"), Err(SweepRefusal::Grammar));
        assert_eq!(parse(""), Err(SweepRefusal::Grammar));
        assert_eq!(parse("15"), Err(SweepRefusal::Grammar));
        assert_eq!(
            parse("99999999999999999999999999w"),
            Err(SweepRefusal::Unrepresentable)
        );
    }

    #[test]
    fn schema_validation_rejects_invalid_and_non_global_placement()
    -> Result<(), Box<dyn std::error::Error>> {
        let short = yaml(&format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{sweep: 30s}}\n"
        ))?;
        let findings = crate::config::_schema::check(&short, LayerKind::Global);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].key, RUNNER_SWEEP_KEY);
        assert_eq!(findings[0].kind, FindingKind::InvalidValue);

        let project = yaml("schema_version: 9\nproject: demo\nrunner: {sweep: 5m}\n")?;
        let proj_findings = crate::config::_schema::check(&project, LayerKind::Project);
        assert!(
            proj_findings
                .iter()
                .any(|f| f.key == RUNNER_SWEEP_KEY && f.kind == FindingKind::NotPermittedInLayer),
            "expected NotPermittedInLayer at runner.sweep: {proj_findings:?}"
        );

        let company = yaml("schema_version: 8\ncompany: acme\nrunner: {sweep: 5m}\n")?;
        let comp_findings = crate::config::_schema::check(&company, LayerKind::Company);
        assert!(
            comp_findings
                .iter()
                .any(|f| f.key == RUNNER_SWEEP_KEY && f.kind == FindingKind::NotPermittedInLayer),
            "expected NotPermittedInLayer at runner.sweep in company layer: {comp_findings:?}"
        );
        Ok(())
    }

    #[test]
    fn effective_config_defaults_to_30m_and_global_schema_publishes_default()
    -> Result<(), Box<dyn std::error::Error>> {
        let home = Home::at_user_home("/unused".into());
        let defaulted = Configuration::from_layers(
            &home,
            Some(yaml(&format!("schema_version: {GLOBAL_SCHEMA_VERSION}\n"))?),
            None,
        )?;
        assert_eq!(defaulted.runner_sweep()?, DEFAULT_SWEEP);

        let custom = Configuration::from_layers(
            &home,
            Some(yaml(&format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{sweep: 2m}}\n"
            ))?),
            None,
        )?;
        assert_eq!(custom.runner_sweep()?, Duration::from_secs(120));

        let global_schema = layer_json_schema(LayerKind::Global);
        let sweep_schema = &global_schema["properties"]["runner"]["properties"]["sweep"];
        assert_eq!(sweep_schema["default"], DEFAULT_SWEEP_TEXT);
        assert_eq!(sweep_schema["pattern"], SWEEP_PATTERN);

        let project_schema = layer_json_schema(LayerKind::Project);
        assert!(
            project_schema["properties"]["runner"]["properties"]
                .get("sweep")
                .is_none()
        );
        let editor = editor_schema();
        assert!(
            editor["properties"]["runner"]["properties"]
                .get("sweep")
                .is_none()
        );
        Ok(())
    }
}
