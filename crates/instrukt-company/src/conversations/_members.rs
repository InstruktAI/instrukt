//! People who become one of a company's own on a connector, recorded once as a
//! company event (`project/instrukt/spec/feature/company/conversations`, A
//! person joins). What follows is the procedure's that subscribes to it.
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_runner::event_log::record_local_on;
use instrukt_runner::events::CompanyMemberJoined;
use instrukt_runner::state::{RunnerState, StateError};
use jiff::Timestamp;

use super::ConversationError;

/// Record that `member` joined `company` on `connector` and announce it at
/// once. A joining already recorded stays the one it was.
pub(crate) fn record_member_joined(
    home: &Home,
    company: &ProjectSlug,
    connector: &str,
    member: &str,
    now: Timestamp,
) -> Result<(), ConversationError> {
    let envelope = CompanyMemberJoined {
        company: company.clone(),
        connector: connector.to_owned(),
        member: member.to_owned(),
    }
    .envelope(&crate::website_chat::emission_context(home, now))
    .map_err(|error| ConversationError::Refused(error.to_string()))?;
    RunnerState::new(home).write::<_, StateError>(|tx| record_local_on(tx, &envelope, now))?;
    instrukt_runner::transport::announce(home, now);
    Ok(())
}
