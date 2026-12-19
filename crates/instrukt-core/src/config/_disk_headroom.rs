//! Global runner disk-headroom floor (`runner.disk_headroom_floor` in
//! `~/.instrukt/instrukt.yaml`) (`project/instrukt/spec/domain/configuration`,
//! `project/instrukt/spec/feature/configuration/layered-configuration`).
//!
//! Defaults to [`DEFAULT_DISK_HEADROOM_FLOOR_GIB`] GiB with a fixed
//! [`DISK_HEADROOM_RECOVERY_MARGIN_GIB`] GiB recovery margin, and enforces that
//! both the floor and recovery mark fit in unsigned 64-bit bytes.

use serde_yaml_ng::Value;

use super::_error::FindingKind;
use super::_schema::KeyFinding;

/// Global-only key naming the runner's minimum available disk headroom in GiB.
pub const RUNNER_DISK_HEADROOM_FLOOR_KEY: &str = "runner.disk_headroom_floor";

/// Exact bytes per gibibyte (1 GiB = 2^30 bytes).
pub const BYTES_PER_GIB: u64 = 1024 * 1024 * 1024;

/// Default `runner.disk_headroom_floor` in whole GiB when the global layer omits
/// the key.
pub const DEFAULT_DISK_HEADROOM_FLOOR_GIB: u64 = 30;

/// Fixed hysteresis recovery margin above the floor, in whole GiB.
pub const DISK_HEADROOM_RECOVERY_MARGIN_GIB: u64 = 5;

/// Minimum permitted `runner.disk_headroom_floor` in whole GiB.
pub const MIN_DISK_HEADROOM_FLOOR_GIB: u64 = 1;

/// Maximum permitted `runner.disk_headroom_floor` in whole GiB such that both
/// `floor * BYTES_PER_GIB` and `(floor + recovery_margin) * BYTES_PER_GIB` fit
/// in `u64`.
pub const MAX_DISK_HEADROOM_FLOOR_GIB: u64 =
    (u64::MAX / BYTES_PER_GIB) - DISK_HEADROOM_RECOVERY_MARGIN_GIB;

/// Typed disk headroom admission thresholds resolved from configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskHeadroomThresholds {
    floor_gib: u64,
    floor_bytes: u64,
    recovery_gib: u64,
    recovery_bytes: u64,
}

impl DiskHeadroomThresholds {
    /// Default thresholds derived from [`DEFAULT_DISK_HEADROOM_FLOOR_GIB`] and
    /// [`DISK_HEADROOM_RECOVERY_MARGIN_GIB`].
    pub const fn default_thresholds() -> Self {
        let floor_gib = DEFAULT_DISK_HEADROOM_FLOOR_GIB;
        let recovery_gib = floor_gib + DISK_HEADROOM_RECOVERY_MARGIN_GIB;
        Self {
            floor_gib,
            floor_bytes: floor_gib * BYTES_PER_GIB,
            recovery_gib,
            recovery_bytes: recovery_gib * BYTES_PER_GIB,
        }
    }

    /// Constructs thresholds from a whole-GiB floor, refusing non-positive
    /// values and any value whose floor or recovery mark would overflow `u64`
    /// bytes.
    pub fn from_floor_gib(floor_gib: u64) -> Result<Self, DiskHeadroomRefusal> {
        if floor_gib < MIN_DISK_HEADROOM_FLOOR_GIB {
            return Err(DiskHeadroomRefusal::NotPositive);
        }
        let floor_bytes = floor_gib
            .checked_mul(BYTES_PER_GIB)
            .ok_or(DiskHeadroomRefusal::Overflow)?;
        let recovery_gib = floor_gib
            .checked_add(DISK_HEADROOM_RECOVERY_MARGIN_GIB)
            .ok_or(DiskHeadroomRefusal::Overflow)?;
        let recovery_bytes = recovery_gib
            .checked_mul(BYTES_PER_GIB)
            .ok_or(DiskHeadroomRefusal::Overflow)?;
        Ok(Self {
            floor_gib,
            floor_bytes,
            recovery_gib,
            recovery_bytes,
        })
    }

    /// Configured floor in whole GiB.
    pub const fn floor_gib(self) -> u64 {
        self.floor_gib
    }

    /// Configured floor in bytes.
    pub const fn floor_bytes(self) -> u64 {
        self.floor_bytes
    }

    /// Recovery mark (`floor + margin`) in whole GiB.
    pub const fn recovery_gib(self) -> u64 {
        self.recovery_gib
    }

    /// Recovery mark (`floor + margin`) in bytes.
    pub const fn recovery_bytes(self) -> u64 {
        self.recovery_bytes
    }
}

impl Default for DiskHeadroomThresholds {
    fn default() -> Self {
        Self::default_thresholds()
    }
}

/// Why a YAML value is not a valid `runner.disk_headroom_floor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskHeadroomRefusal {
    /// Not a whole integer (for example a string, boolean, float, null, or map).
    NotInteger,
    /// Zero or negative integer.
    NotPositive,
    /// Floor or recovery mark exceeds unsigned 64-bit bytes.
    Overflow,
}

impl DiskHeadroomRefusal {
    pub(super) fn reason(self) -> String {
        match self {
            Self::NotInteger => format!(
                "expected a positive whole integer in GiB (1..={MAX_DISK_HEADROOM_FLOOR_GIB})"
            ),
            Self::NotPositive => format!(
                "must be a positive whole integer of at least {MIN_DISK_HEADROOM_FLOOR_GIB} GiB"
            ),
            Self::Overflow => format!(
                "must be at most {MAX_DISK_HEADROOM_FLOOR_GIB} GiB so the floor and +{DISK_HEADROOM_RECOVERY_MARGIN_GIB} GiB recovery mark fit in 64-bit bytes"
            ),
        }
    }
}

impl std::fmt::Display for DiskHeadroomRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.reason())
    }
}

impl std::error::Error for DiskHeadroomRefusal {}

/// Parses a `runner.disk_headroom_floor` YAML value into typed thresholds.
pub fn parse_value(value: &Value) -> Result<DiskHeadroomThresholds, DiskHeadroomRefusal> {
    let Value::Number(number) = value else {
        return Err(DiskHeadroomRefusal::NotInteger);
    };
    if let Some(gib) = number.as_u64() {
        return DiskHeadroomThresholds::from_floor_gib(gib);
    }
    if number.as_i64().is_some_and(|n| n <= 0) {
        return Err(DiskHeadroomRefusal::NotPositive);
    }
    Err(DiskHeadroomRefusal::NotInteger)
}

/// Validates a `runner.disk_headroom_floor` value in the global layer.
pub(super) fn check(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    if let Err(refusal) = parse_value(value) {
        out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            refusal.reason(),
        ));
    }
}

#[derive(schemars::JsonSchema)]
#[schemars(
    transparent,
    extend(
        "default" = DEFAULT_DISK_HEADROOM_FLOOR_GIB,
        "description" = format!(
            "Minimum available disk headroom in positive whole GiB required before unattended work-phase pickup (default {DEFAULT_DISK_HEADROOM_FLOOR_GIB} GiB, fixed +{DISK_HEADROOM_RECOVERY_MARGIN_GIB} GiB recovery margin; range {MIN_DISK_HEADROOM_FLOOR_GIB}..={MAX_DISK_HEADROOM_FLOOR_GIB} GiB)."
        ),
    )
)]
struct DiskHeadroomFloorSchema {
    #[schemars(range(min = MIN_DISK_HEADROOM_FLOOR_GIB, max = MAX_DISK_HEADROOM_FLOOR_GIB))]
    _floor_gib: u64,
}

/// JSON Schema of global-only `runner.disk_headroom_floor`.
pub(super) fn json_schema() -> serde_json::Value {
    super::_schema::schema_for::<DiskHeadroomFloorSchema>()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{
        COMPANY_SCHEMA_VERSION, Configuration, FindingKind, GLOBAL_SCHEMA_VERSION, LayerKind,
        PROJECT_SCHEMA_VERSION, editor_schema, layer_json_schema,
    };
    use crate::home::Home;

    fn yaml(text: &str) -> Result<Value, serde_yaml_ng::Error> {
        serde_yaml_ng::from_str(text)
    }

    #[test]
    fn default_thresholds_match_production_floor_and_recovery_margin()
    -> Result<(), Box<dyn std::error::Error>> {
        let thresholds = DiskHeadroomThresholds::default();
        assert_eq!(
            thresholds,
            DiskHeadroomThresholds::from_floor_gib(DEFAULT_DISK_HEADROOM_FLOOR_GIB)?
        );
        assert_eq!(
            thresholds.recovery_bytes(),
            thresholds.floor_bytes() + DISK_HEADROOM_RECOVERY_MARGIN_GIB * BYTES_PER_GIB
        );
        Ok(())
    }

    #[test]
    fn parses_custom_whole_gib_floor() -> Result<(), Box<dyn std::error::Error>> {
        let custom = parse_value(&yaml("50")?)?;
        assert_eq!(custom.floor_gib(), 50);
        assert_eq!(custom.floor_bytes(), 50 * BYTES_PER_GIB);
        assert_eq!(
            custom.recovery_gib(),
            50 + DISK_HEADROOM_RECOVERY_MARGIN_GIB
        );
        assert_eq!(
            custom.recovery_bytes(),
            (50 + DISK_HEADROOM_RECOVERY_MARGIN_GIB) * BYTES_PER_GIB
        );
        Ok(())
    }

    #[test]
    fn parses_maximum_floor_without_recovery_overflow() -> Result<(), Box<dyn std::error::Error>> {
        let max = parse_value(&yaml(&MAX_DISK_HEADROOM_FLOOR_GIB.to_string())?)?;
        assert_eq!(max.floor_gib(), MAX_DISK_HEADROOM_FLOOR_GIB);
        assert_eq!(
            max.recovery_gib(),
            MAX_DISK_HEADROOM_FLOOR_GIB + DISK_HEADROOM_RECOVERY_MARGIN_GIB
        );
        assert_eq!(max.recovery_bytes(), max.recovery_gib() * BYTES_PER_GIB);
        assert!(max.recovery_bytes() > max.floor_bytes());
        Ok(())
    }

    #[test]
    fn parse_value_rejects_zero_as_not_positive() -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(
            parse_value(&yaml("0")?),
            Err(DiskHeadroomRefusal::NotPositive)
        );
        Ok(())
    }

    #[test]
    fn parse_value_rejects_negative_as_not_positive() -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(
            parse_value(&yaml("-1")?),
            Err(DiskHeadroomRefusal::NotPositive)
        );
        Ok(())
    }

    #[test]
    fn parse_value_rejects_non_integer_value() -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(
            parse_value(&yaml("'off'")?),
            Err(DiskHeadroomRefusal::NotInteger)
        );
        Ok(())
    }

    #[test]
    fn parse_value_rejects_recovery_overflow_above_max_floor()
    -> Result<(), Box<dyn std::error::Error>> {
        let recovery_overflow = MAX_DISK_HEADROOM_FLOOR_GIB + 1;
        assert_eq!(
            parse_value(&yaml(&recovery_overflow.to_string())?),
            Err(DiskHeadroomRefusal::Overflow)
        );
        Ok(())
    }

    #[test]
    fn parse_value_rejects_floor_byte_overflow() -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(
            parse_value(&yaml(&u64::MAX.to_string())?),
            Err(DiskHeadroomRefusal::Overflow)
        );
        Ok(())
    }

    #[test]
    fn schema_validation_rejects_disk_headroom_floor_in_project_layer()
    -> Result<(), Box<dyn std::error::Error>> {
        let project = yaml(&format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nrunner: {{disk_headroom_floor: 20}}\n"
        ))?;
        let findings = crate::config::_schema::check(&project, LayerKind::Project);
        assert!(
            findings.iter().any(|f| {
                f.key == RUNNER_DISK_HEADROOM_FLOOR_KEY
                    && f.kind == FindingKind::NotPermittedInLayer
            }),
            "expected NotPermittedInLayer in project layer: {findings:?}"
        );
        Ok(())
    }

    #[test]
    fn schema_validation_rejects_disk_headroom_floor_in_company_layer()
    -> Result<(), Box<dyn std::error::Error>> {
        let company = yaml(&format!(
            "schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\nrunner: {{disk_headroom_floor: 20}}\n"
        ))?;
        let findings = crate::config::_schema::check(&company, LayerKind::Company);
        assert!(
            findings.iter().any(|f| {
                f.key == RUNNER_DISK_HEADROOM_FLOOR_KEY
                    && f.kind == FindingKind::NotPermittedInLayer
            }),
            "expected NotPermittedInLayer in company layer: {findings:?}"
        );
        Ok(())
    }

    #[test]
    fn effective_config_defaults_and_reads_custom_floor() -> Result<(), Box<dyn std::error::Error>>
    {
        let home = Home::at_user_home("/unused".into());
        let defaulted = Configuration::from_layers(
            &home,
            Some(yaml(&format!("schema_version: {GLOBAL_SCHEMA_VERSION}\n"))?),
            None,
        )?;
        assert_eq!(
            defaulted.runner_disk_headroom()?,
            DiskHeadroomThresholds::default()
        );

        let custom = Configuration::from_layers(
            &home,
            Some(yaml(&format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{disk_headroom_floor: 42}}\n"
            ))?),
            None,
        )?;
        let thresholds = custom.runner_disk_headroom()?;
        assert_eq!(thresholds.floor_gib(), 42);
        assert_eq!(thresholds.floor_bytes(), 42 * BYTES_PER_GIB);
        assert_eq!(thresholds.recovery_gib(), 47);
        assert_eq!(thresholds.recovery_bytes(), 47 * BYTES_PER_GIB);
        Ok(())
    }

    #[test]
    fn global_schema_publishes_floor_bounds_and_default_while_project_and_editor_omit_it() {
        let global_schema = layer_json_schema(LayerKind::Global);
        let floor_schema =
            &global_schema["properties"]["runner"]["properties"]["disk_headroom_floor"];
        assert_eq!(floor_schema["type"], "integer");
        assert_eq!(floor_schema["minimum"], MIN_DISK_HEADROOM_FLOOR_GIB);
        assert_eq!(floor_schema["maximum"], MAX_DISK_HEADROOM_FLOOR_GIB);
        assert_eq!(floor_schema["default"], DEFAULT_DISK_HEADROOM_FLOOR_GIB);

        let project_schema = layer_json_schema(LayerKind::Project);
        assert!(
            project_schema["properties"]["runner"]["properties"]
                .get("disk_headroom_floor")
                .is_none()
        );

        let editor = editor_schema();
        assert!(
            editor["properties"]["runner"]["properties"]
                .get("disk_headroom_floor")
                .is_none()
        );
    }
}
