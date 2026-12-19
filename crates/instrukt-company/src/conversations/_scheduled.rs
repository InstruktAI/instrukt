//! Native provider-backed scheduled chat messages (`instrukt company message --at`
//! and `instrukt company scheduled list|cancel`) confined to the calling
//! session's bound `(company, connector)` with zero local schedule/outbox
//! storage (`project/instrukt/spec/feature/company/conversations`,
//! `sdlc/policy/state-storage`).
use std::str::FromStr;

use instrukt_connector::{ScheduledMessage, TargetSpec};
use instrukt_core::home::Home;
use instrukt_core::ids::SessionRef;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::RegisteredKind;

use super::_outbound::open_bound_connector;
use super::ConversationError;

/// Target, body, and explicit-offset future delivery time for a native
/// scheduled chat message.
pub struct ScheduleOutreachRequest<'a> {
    pub to: &'a str,
    pub text: &'a str,
    pub at: &'a str,
}

/// Summary of a native scheduled chat message created on the bound connector.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledOutreach {
    pub company: String,
    pub connector: String,
    pub conversation: String,
    pub display: String,
    pub is_direct: bool,
    pub id: String,
    pub post_at: Timestamp,
}

/// Identifier and optional conversation for cancelling a pending native
/// scheduled chat message.
pub struct CancelScheduledRequest<'a> {
    pub id: &'a str,
    pub conversation: Option<&'a str>,
}

/// Summary of a cancelled native scheduled chat message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CancelledScheduledMessage {
    pub company: String,
    pub connector: String,
    pub conversation: String,
    pub id: String,
}

/// Parse an explicit-offset ISO-8601 / RFC 3339 timestamp and require it to
/// fall strictly after `now` at Unix-second granularity.
fn parse_future_timestamp(raw: &str, now: Timestamp) -> Result<Timestamp, ConversationError> {
    let trimmed = raw.trim();
    let parsed = Timestamp::from_str(trimmed).map_err(|_| {
        ConversationError::Refused(format!(
            "invalid `--at` timestamp `{trimmed}`: expected an ISO-8601 timestamp with an explicit UTC (`Z`) or numeric timezone offset (for example `2026-12-20T09:00:00Z` or `2026-12-20T09:00:00+01:00`)"
        ))
    })?;
    if parsed.as_second() <= now.as_second() {
        return Err(ConversationError::Refused(format!(
            "`--at` timestamp `{trimmed}` must be in the future (current time is `{now}`)"
        )));
    }
    Ok(parsed)
}

/// Schedule a verbatim message for future delivery directly on the calling
/// session's bound `(company, connector)` with zero local queue/outbox writes.
pub fn schedule_outreach(
    home: &Home,
    caller: &SessionRef,
    builders: &[RegisteredKind],
    env_lookup: &dyn Fn(&str) -> Option<String>,
    meter: &instrukt_outside::CallMeter,
    request: ScheduleOutreachRequest<'_>,
    now: Timestamp,
) -> Result<ScheduledOutreach, ConversationError> {
    if request.text.trim().is_empty() {
        return Err(ConversationError::Refused(
            "message text must not be empty".into(),
        ));
    }
    let post_at = parse_future_timestamp(request.at, now)?;
    let spec =
        TargetSpec::parse(request.to).map_err(|err| ConversationError::Refused(err.to_string()))?;
    let (binding, connector) = open_bound_connector(
        home,
        caller,
        builders,
        env_lookup,
        meter,
        "company.message",
        now,
    )?;
    if !connector.supports_scheduled_messages() {
        return Err(ConversationError::Refused(
            "this connector does not support scheduled messages".into(),
        ));
    }
    let limit = connector.limits().message_chars;
    let chars = request.text.chars().count();
    if chars > limit {
        return Err(ConversationError::Refused(format!(
            "scheduled message text is {chars} characters, exceeding this connector's single-message limit of {limit} characters"
        )));
    }
    let resolved = instrukt_outside::runtime::block_on(connector.resolve_target(&spec))
        .map_err(|err| ConversationError::Refused(err.to_string()))?
        .map_err(|err| ConversationError::Refused(err.to_string()))?;
    let receipt = instrukt_outside::runtime::block_on(connector.schedule_message(
        &resolved.conversation,
        request.text,
        post_at,
    ))
    .map_err(|err| ConversationError::Refused(err.to_string()))??;
    let is_direct = resolved.is_direct();
    Ok(ScheduledOutreach {
        company: binding.company.to_string(),
        connector: binding.connector,
        conversation: receipt.conversation,
        display: resolved.display,
        is_direct,
        id: receipt.id,
        post_at: receipt.post_at,
    })
}

/// List pending native scheduled messages created by the calling session's
/// bound `(company, connector)`, optionally filtered to `to`.
pub fn list_scheduled_messages(
    home: &Home,
    caller: &SessionRef,
    builders: &[RegisteredKind],
    env_lookup: &dyn Fn(&str) -> Option<String>,
    meter: &instrukt_outside::CallMeter,
    to: Option<&str>,
    now: Timestamp,
) -> Result<Vec<ScheduledMessage>, ConversationError> {
    let spec = to
        .map(TargetSpec::parse)
        .transpose()
        .map_err(|err| ConversationError::Refused(err.to_string()))?;
    let (_binding, connector) = open_bound_connector(
        home,
        caller,
        builders,
        env_lookup,
        meter,
        "company.scheduled.list",
        now,
    )?;
    if !connector.supports_scheduled_messages() {
        return Err(ConversationError::Refused(
            "this connector does not support scheduled messages".into(),
        ));
    }
    let resolved = match spec {
        Some(spec) => Some(
            instrukt_outside::runtime::block_on(connector.resolve_target(&spec))
                .map_err(|err| ConversationError::Refused(err.to_string()))?
                .map_err(|err| ConversationError::Refused(err.to_string()))?,
        ),
        None => None,
    };
    let result =
        instrukt_outside::runtime::block_on(connector.list_scheduled_messages(resolved.as_ref()))
            .map_err(|err| ConversationError::Refused(err.to_string()))?;
    Ok(result?)
}

/// Cancel a pending native scheduled message by provider identifier on the
/// calling session's bound `(company, connector)`.
pub fn cancel_scheduled_message(
    home: &Home,
    caller: &SessionRef,
    builders: &[RegisteredKind],
    env_lookup: &dyn Fn(&str) -> Option<String>,
    meter: &instrukt_outside::CallMeter,
    request: CancelScheduledRequest<'_>,
    now: Timestamp,
) -> Result<CancelledScheduledMessage, ConversationError> {
    let trimmed_id = request.id.trim();
    if trimmed_id.is_empty() {
        return Err(ConversationError::Refused(
            "scheduled message `--id` must not be empty".into(),
        ));
    }
    let trimmed_conv = match request.conversation {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(ConversationError::Refused(
                    "`--conversation` must not be empty when provided".into(),
                ));
            }
            Some(trimmed)
        }
        None => None,
    };
    let (binding, connector) = open_bound_connector(
        home,
        caller,
        builders,
        env_lookup,
        meter,
        "company.scheduled.cancel",
        now,
    )?;
    if !connector.supports_scheduled_messages() {
        return Err(ConversationError::Refused(
            "this connector does not support scheduled messages".into(),
        ));
    }
    let cancelled_conv = instrukt_outside::runtime::block_on(
        connector.cancel_scheduled_message(trimmed_id, trimmed_conv),
    )
    .map_err(|err| ConversationError::Refused(err.to_string()))??;
    Ok(CancelledScheduledMessage {
        company: binding.company.to_string(),
        connector: binding.connector,
        conversation: cancelled_conv,
        id: trimmed_id.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_future_timestamp_requires_explicit_offset_and_future_second() {
        let now = Timestamp::from_str("2026-12-19T10:00:00Z").unwrap();

        let utc = parse_future_timestamp("2026-12-19T10:01:00Z", now).expect("future UTC");
        assert_eq!(utc, Timestamp::from_str("2026-12-19T10:01:00Z").unwrap());

        let with_offset =
            parse_future_timestamp("2026-12-19T12:00:00+01:00", now).expect("future offset");
        assert_eq!(
            with_offset,
            Timestamp::from_str("2026-12-19T11:00:00Z").unwrap()
        );

        // Naive datetime without offset is refused.
        assert!(parse_future_timestamp("2026-12-19T12:00:00", now).is_err());
        // Same-second and past timestamps are refused.
        assert!(parse_future_timestamp("2026-12-19T10:00:00.500Z", now).is_err());
        assert!(parse_future_timestamp("2026-12-19T09:59:59Z", now).is_err());
    }
}
