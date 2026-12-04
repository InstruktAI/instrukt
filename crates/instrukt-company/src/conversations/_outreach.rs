//! Reachable target discovery (`instrukt company targets`) and direct outreach
//! (`instrukt company message`) for active company conversation sessions.
//!
//! Invariants:
//! - Strictly confined to the calling session's bound `(company, connector)`
//!   read via lock-free WAL `StateRead`, loading only that company's
//!   configuration and secrets (never unrelated companies/projects and never
//!   acquiring `state/writer.lock`).
//! - Direct outreach rides the existing `state/company-replies.db` outbox with
//!   `turn = 'outreach:<id>'` and `ReplyOrigin::DirectOrCrossConversation`
//!   (`turn_message = NULL`, `turn_input_id = NULL`), so the calling session's
//!   active turn is never settled prematurely and no duplicate messaging queue
//!   or phantom `connected_conversations` row is introduced.
use std::sync::Arc;

use instrukt_connector::{Connector, ConnectorError, ReachableTargets, SecretResolver, TargetSpec};
use instrukt_core::config::{Configuration, SecretSource, resolve_secret_from};
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, SessionRef};
use instrukt_outside::{Gate, Report};
use instrukt_runner::keyed;
use instrukt_runner::state::StateError;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::BuildKind;
use crate::connector_host::declared_values;

use super::_relay::split;
use super::_replies_db::{OutboxEntry, ReplyOrigin, write_outbox_pieces};
use super::_speaker::{ConversationBinding, conversation_binding};
use super::ConversationError;

/// Summary of a direct outreach message queued into the company replies outbox.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueuedOutreach {
    pub company: String,
    pub connector: String,
    pub conversation: String,
    pub display: String,
    pub is_direct: bool,
    pub turn: String,
    pub pieces: usize,
}

struct CompanySecretResolver<'a> {
    home: &'a Home,
    company: ProjectSlug,
}

impl SecretResolver for CompanySecretResolver<'_> {
    fn resolve(&self, reference: &str) -> Result<String, ConnectorError> {
        resolve_secret_from(
            self.home,
            &SecretSource::Company(self.company.clone()),
            reference,
        )
        .map_err(|err| ConnectorError::new(err.to_string()))
    }
}

fn open_bound_connector(
    home: &Home,
    caller: &SessionRef,
    builders: &[BuildKind],
    env_lookup: &dyn Fn(&str) -> Option<String>,
    now: Timestamp,
) -> Result<(ConversationBinding, Box<dyn Connector>), ConversationError> {
    let Some(binding) = conversation_binding(home, caller).map_err(StateError::from)? else {
        return Err(ConversationError::Refused(
            "this session is not bound to an active company conversation".into(),
        ));
    };
    let cfg = Configuration::load_company(home, &binding.company)?;
    let declared = cfg
        .connectors()?
        .into_iter()
        .find(|declared| declared.key == binding.connector)
        .ok_or_else(|| {
            ConversationError::Refused(format!(
                "connector `{}` is no longer declared for company `{}`",
                binding.connector, binding.company
            ))
        })?;
    let gate = Gate::new(
        Arc::new(move || now),
        Arc::new(std::time::Instant::now),
        Report::to(|_| {}),
    );
    let mut matching_kind = None;
    for build in builders {
        let kind = build(env_lookup, gate.clone())?;
        if kind.declaration().key == declared.kind {
            matching_kind = Some(kind);
            break;
        }
    }
    let kind = matching_kind.ok_or_else(|| {
        ConversationError::Refused(format!(
            "connector kind `{}` is not registered in this build",
            declared.kind
        ))
    })?;
    let secrets = CompanySecretResolver {
        home,
        company: binding.company.clone(),
    };
    let connector = kind.open(
        binding.company.as_str(),
        &binding.connector,
        &declared_values(&declared.entry),
        &secrets,
    )?;
    Ok((binding, connector))
}

/// List reachable channels and full workspace members for the calling
/// session's bound `(company, connector)`.
pub fn list_targets(
    home: &Home,
    caller: &SessionRef,
    builders: &[BuildKind],
    env_lookup: &dyn Fn(&str) -> Option<String>,
    now: Timestamp,
) -> Result<ReachableTargets, ConversationError> {
    let (_binding, connector) = open_bound_connector(home, caller, builders, env_lookup, now)?;
    let result = instrukt_outside::runtime::block_on(connector.list_targets())
        .map_err(|err| ConversationError::Refused(err.to_string()))?;
    Ok(result?)
}

/// Resolve `to` (`<email>`, `#<channel>`, or raw conversation id) within the
/// calling session's bound `(company, connector)` and queue a verbatim outreach
/// message into `state/company-replies.db`.
pub fn queue_outreach(
    home: &Home,
    caller: &SessionRef,
    builders: &[BuildKind],
    env_lookup: &dyn Fn(&str) -> Option<String>,
    to: &str,
    text: &str,
    now: Timestamp,
) -> Result<QueuedOutreach, ConversationError> {
    if text.trim().is_empty() {
        return Err(ConversationError::Refused(
            "message text must not be empty".into(),
        ));
    }
    let spec = TargetSpec::parse(to).map_err(|err| ConversationError::Refused(err.to_string()))?;
    let (binding, connector) = open_bound_connector(home, caller, builders, env_lookup, now)?;
    let resolved = instrukt_outside::runtime::block_on(connector.resolve_target(&spec))
        .map_err(|err| ConversationError::Refused(err.to_string()))?
        .map_err(|err| ConversationError::Refused(err.to_string()))?;
    let parts = split(text, connector.limits().message_chars);
    if parts.is_empty() {
        return Err(ConversationError::Refused(
            "message text must not be empty".into(),
        ));
    }
    let outreach_id = format!("outreach:{}", keyed::request_id()?);
    let queued = write_outbox_pieces(
        home,
        &OutboxEntry {
            company: &binding.company,
            connector: &binding.connector,
            conversation: &resolved.conversation,
            reply_id: &outreach_id,
            origin: &ReplyOrigin::DirectOrCrossConversation,
            parts: &parts,
            now,
        },
    )?;
    Ok(QueuedOutreach {
        company: queued.company,
        connector: queued.connector,
        conversation: resolved.conversation,
        display: resolved.display,
        is_direct: resolved.is_direct,
        turn: queued.turn,
        pieces: queued.pieces,
    })
}
