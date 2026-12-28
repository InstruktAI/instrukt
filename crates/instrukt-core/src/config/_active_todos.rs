//! Limit on a project's todos worked on at once (`runner.max_active_todos`,
//! global, overridable in a project)
//! (`project/instrukt/spec/domain/configuration`,
//! `project/instrukt/spec/feature/configuration/layered-configuration`).

use std::num::NonZeroU32;

use serde_yaml_ng::Value;

use super::_error::FindingKind;
use super::_schema::KeyFinding;

/// Key limiting how many of a project's todos are worked on at once.
pub const RUNNER_MAX_ACTIVE_TODOS_KEY: &str = "runner.max_active_todos";

/// Default `runner.max_active_todos` when no layer declares it.
pub const DEFAULT_MAX_ACTIVE_TODOS: NonZeroU32 = NonZeroU32::MIN.saturating_add(4);

/// Why a refused `runner.max_active_todos` value is refused.
pub(super) const REFUSAL: &str =
    "must be a positive whole number of todos; stop automatic pickup with runner.autostart";

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
#[schemars(extend(
    "default" = DEFAULT_MAX_ACTIVE_TODOS,
    "description" = format!(
        "How many of a project's todos are worked on at once on this computer (default {DEFAULT_MAX_ACTIVE_TODOS})."
    ),
))]
struct MaxActiveTodosWire(NonZeroU32);

/// Parses a `runner.max_active_todos` YAML value; `None` when it is not a
/// positive whole number.
pub(super) fn parse_value(value: &Value) -> Option<NonZeroU32> {
    serde_yaml_ng::from_value::<MaxActiveTodosWire>(value.clone())
        .ok()
        .map(|wire| wire.0)
}

/// Validates a `runner.max_active_todos` value.
pub(super) fn check(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    if parse_value(value).is_none() {
        out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            REFUSAL.to_owned(),
        ));
    }
}

/// JSON Schema of `runner.max_active_todos`.
pub(super) fn json_schema() -> serde_json::Value {
    super::_schema::schema_for::<MaxActiveTodosWire>()
}
