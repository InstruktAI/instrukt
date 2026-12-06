//! Wire payload for inbound company conversation messages, deterministic
//! JetStream message identity, connector demand discovery, and display titles.
use instrukt_connector::{ConversationDisplay, Incoming};
use instrukt_core::config::{Admitted, ConfigError, DeclaredConnector};
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{ConversationError, LOG_TARGET};

/// Wire message published by thin protocol connectors onto `INSTRUKT_CONVERSATIONS`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InboundConversationMessage {
    pub company: String,
    pub incoming: Incoming,
}

/// Deterministic JetStream `Nats-Msg-Id` for an inbound company conversation
/// message: `conv:<hex(sha256(company + "\0" + connector + "\0" + conversation + "\0" + message))>`.
pub fn message_id(company: &str, incoming: &Incoming) -> String {
    let mut hasher = Sha256::new();
    hasher.update(company.as_bytes());
    hasher.update(b"\0");
    hasher.update(incoming.connector.as_bytes());
    hasher.update(b"\0");
    hasher.update(incoming.conversation.as_bytes());
    hasher.update(b"\0");
    hasher.update(incoming.message.as_bytes());
    format!("conv:{}", hex::encode(hasher.finalize()))
}

pub(super) fn conversation_title(
    company: &str,
    display: Option<&ConversationDisplay>,
    text: &str,
) -> String {
    match display {
        Some(ConversationDisplay::Direct(name)) => {
            format!("{company} · DM with {name}")
        }
        Some(ConversationDisplay::Channel(channel)) => {
            let words = text.split_whitespace().collect::<Vec<_>>();
            let preview = words.iter().take(8).copied().collect::<Vec<_>>().join(" ");
            let shortened = words.len() > 8 || preview.chars().count() > 80;
            let preview = preview.chars().take(80).collect::<String>();
            format!(
                "{company} · #{channel} · \"{preview}{}\"",
                if shortened { "…" } else { "" }
            )
        }
        None => format!("{company} · Slack thread"),
    }
}

/// The company homes whose declared connector `instrukt run` hosts: every
/// valid company home declaring one. Declaring a connector is what gives a
/// company conversations.
pub fn demand(home: &Home) -> Result<Vec<(ProjectSlug, DeclaredConnector)>, ConversationError> {
    let mut hosted = Vec::new();
    for (name, config) in instrukt_core::config::company_homes(home)? {
        match config.and_then(|config| config.connectors()) {
            Ok(declared) => hosted.extend(
                declared
                    .into_iter()
                    .map(|connector| (name.clone(), connector)),
            ),
            Err(ConfigError::NoLayer { .. }) => {}
            Err(error) => {
                tracing::warn!(target: LOG_TARGET, event = "connector_declaration_unreadable", company = %name, error = %error);
            }
        }
    }
    Ok(hosted)
}

/// The connectors the runner hosts: each admitted company's declared
/// connectors, by key.
pub fn admitted_demand(admitted: &Admitted) -> Vec<(ProjectSlug, String)> {
    admitted
        .companies()
        .iter()
        .flat_map(|company| {
            company
                .connectors
                .iter()
                .map(|declared| (company.name.clone(), declared.key.clone()))
        })
        .collect()
}
