//! Global runner safety-sweep cadence (`runner.sweep` in `~/.instrukt/instrukt.yaml`)
//! (`project/instrukt/spec/domain/configuration`,
//! `project/instrukt/spec/feature/configuration/layered-configuration`).
//!
//! Defaults to [`DEFAULT_SWEEP`] and enforces [`MIN_SWEEP`] using the shared
//! whole-unit duration grammar in `_thread_retention::parse_whole_unit_span`.

use std::time::Duration;

use serde_yaml_ng::Value;

use super::_error::FindingKind;
use super::_schema::KeyFinding;
use super::_thread_retention::{
    SpanRefusal, UNREPRESENTABLE_SPAN_REASON, WHOLE_UNIT_SPAN_GRAMMAR, parse_whole_unit_span,
};

/// Global-only key naming the runner's safety-sweep cadence.
pub const RUNNER_SWEEP_KEY: &str = "runner.sweep";

/// Default `runner.sweep` cadence when the global layer omits the key.
pub const DEFAULT_SWEEP: Duration = Duration::from_secs(30 * 60);

/// Default `runner.sweep` cadence rendered in configuration text.
pub fn default_sweep_text() -> String {
    format_duration(DEFAULT_SWEEP)
}

/// Minimum permitted `runner.sweep` cadence.
pub const MIN_SWEEP: Duration = Duration::from_secs(60);

/// Published duration grammar as a JSON Schema pattern; [`parse`] enforces the
/// same grammar plus representability and the [`MIN_SWEEP`] lower bound.
pub(super) const SWEEP_PATTERN: &str = "^[1-9][0-9]*[smhdw]$";

/// Why a text is no valid `runner.sweep` cadence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SweepRefusal {
    /// Fails the shared whole-unit duration grammar.
    Grammar,
    /// Below [`MIN_SWEEP`].
    TooShort,
    /// A span longer than instrukt can represent.
    Unrepresentable,
}

impl SweepRefusal {
    pub(super) fn reason(self) -> String {
        match self {
            Self::Grammar => format!("expected {WHOLE_UNIT_SPAN_GRAMMAR}"),
            Self::TooShort => format!(
                "runner.sweep must be at least {}",
                format_duration(MIN_SWEEP)
            ),
            Self::Unrepresentable => UNREPRESENTABLE_SPAN_REASON.into(),
        }
    }
}

fn format_duration(duration: Duration) -> String {
    let secs = duration.as_secs();
    if secs >= 60 && secs.is_multiple_of(60) {
        format!("{}m", secs / 60)
    } else {
        format!("{secs}s")
    }
}

/// Parses a `runner.sweep` duration string through the shared whole-unit span
/// parser and enforces [`MIN_SWEEP`].
pub fn parse(text: &str) -> Result<Duration, SweepRefusal> {
    let span = parse_whole_unit_span(text).map_err(|refusal| match refusal {
        SpanRefusal::Grammar => SweepRefusal::Grammar,
        SpanRefusal::Unrepresentable => SweepRefusal::Unrepresentable,
    })?;
    let duration = Duration::try_from(span).map_err(|_| SweepRefusal::Unrepresentable)?;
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
        "default": default_sweep_text(),
        "description": "Safety-sweep cadence for reading GitHub event sources when webhook deliveries are missed or no ingress is configured.",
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
    fn parses_valid_sweep_cadence() {
        assert_eq!(parse("5m"), Ok(Duration::from_secs(5 * 60)));
    }

    #[test]
    fn rejects_sweep_cadence_below_minimum() {
        assert_eq!(parse("59s"), Err(SweepRefusal::TooShort));
    }

    #[test]
    fn rejects_malformed_sweep_grammar() {
        assert_eq!(parse("0m"), Err(SweepRefusal::Grammar));
    }

    #[test]
    fn rejects_unrepresentable_sweep_span() {
        assert_eq!(
            parse("99999999999999999999999999w"),
            Err(SweepRefusal::Unrepresentable)
        );
    }

    #[test]
    fn schema_validation_rejects_sweep_below_minimum() -> Result<(), Box<dyn std::error::Error>> {
        let short = yaml(&format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{sweep: 30s}}\n"
        ))?;
        let findings = crate::config::_schema::check(&short, LayerKind::Global);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].key, RUNNER_SWEEP_KEY);
        assert_eq!(findings[0].kind, FindingKind::InvalidValue);
        insta::assert_snapshot!(findings[0].message, @"runner.sweep must be at least 1m");
        Ok(())
    }

    #[test]
    fn schema_validation_rejects_sweep_in_project_layer() -> Result<(), Box<dyn std::error::Error>>
    {
        let project = yaml("schema_version: 9\nproject: demo\nrunner: {sweep: 5m}\n")?;
        let findings = crate::config::_schema::check(&project, LayerKind::Project);
        assert!(
            findings
                .iter()
                .any(|f| f.key == RUNNER_SWEEP_KEY && f.kind == FindingKind::NotPermittedInLayer),
            "expected NotPermittedInLayer at runner.sweep: {findings:?}"
        );
        Ok(())
    }

    #[test]
    fn schema_validation_rejects_sweep_in_company_layer() -> Result<(), Box<dyn std::error::Error>>
    {
        let company = yaml("schema_version: 8\ncompany: acme\nrunner: {sweep: 5m}\n")?;
        let findings = crate::config::_schema::check(&company, LayerKind::Company);
        assert!(
            findings
                .iter()
                .any(|f| f.key == RUNNER_SWEEP_KEY && f.kind == FindingKind::NotPermittedInLayer),
            "expected NotPermittedInLayer at runner.sweep in company layer: {findings:?}"
        );
        Ok(())
    }

    #[test]
    fn effective_config_defaults_to_default_sweep() -> Result<(), Box<dyn std::error::Error>> {
        let home = Home::at_user_home("/unused".into());
        let defaulted = Configuration::from_layers(
            &home,
            Some(yaml(&format!("schema_version: {GLOBAL_SCHEMA_VERSION}\n"))?),
            None,
        )?;
        assert_eq!(defaulted.runner_sweep()?, DEFAULT_SWEEP);
        Ok(())
    }

    #[test]
    fn effective_config_reads_custom_global_sweep() -> Result<(), Box<dyn std::error::Error>> {
        let home = Home::at_user_home("/unused".into());
        let custom = Configuration::from_layers(
            &home,
            Some(yaml(&format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{sweep: 2m}}\n"
            ))?),
            None,
        )?;
        assert_eq!(custom.runner_sweep()?, Duration::from_secs(120));
        Ok(())
    }

    #[test]
    fn global_schema_publishes_sweep_default_and_pattern() {
        let global_schema = layer_json_schema(LayerKind::Global);
        let sweep_schema = &global_schema["properties"]["runner"]["properties"]["sweep"];
        insta::assert_snapshot!(sweep_schema["default"].as_str().unwrap_or_default(), @"30m");
        assert_eq!(sweep_schema["pattern"], SWEEP_PATTERN);
    }

    #[test]
    fn project_schema_omits_runner_sweep() {
        let project_schema = layer_json_schema(LayerKind::Project);
        assert!(
            project_schema["properties"]["runner"]["properties"]
                .get("sweep")
                .is_none()
        );
    }

    #[test]
    fn editor_schema_omits_runner_sweep() {
        let editor = editor_schema();
        assert!(
            editor["properties"]["runner"]["properties"]
                .get("sweep")
                .is_none()
        );
    }
}
