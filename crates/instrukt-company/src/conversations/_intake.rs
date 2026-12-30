//! Wire payload for inbound company conversation messages, deterministic
//! JetStream message identity, connector demand discovery, and display titles.
use instrukt_connector::{Attachment, ConnectorError, ConversationDisplay, Incoming};
use instrukt_core::config::{Admitted, ConfigError, DeclaredConnector};
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_runner::interfaces::ConversationPublisher;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::_attachments::is_audio_media_type;
use super::_envelopes::control_field;
use super::_scope::BindingScope;
use super::read_back::blocking;
use super::{ConversationError, LOG_TARGET};

/// Trusted internal trigger attached by the verification landing endpoint
/// (never constructible from visitor chat text).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VisitorTrigger {
    VerificationCompleted {
        channel_ref: String,
        challenge_id: String,
    },
}

/// Wire message published by thin protocol connectors (or internal verification
/// triggers) onto `INSTRUKT_CONVERSATIONS`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InboundConversationMessage {
    pub company: String,
    pub incoming: Incoming,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visitor_trigger: Option<VisitorTrigger>,
}

/// Deterministic JetStream `Nats-Msg-Id` for an inbound company conversation
/// message: `conv:<hex(sha256(company + "\0" + connector + "\0" + conversation + "\0" + message))>`.
/// An edit adds `"\0edit\0"` and its time in microseconds, so each edit is
/// delivered once and never dropped as a repeat of its message.
pub fn message_id(company: &str, incoming: &Incoming) -> String {
    let mut hasher = Sha256::new();
    hasher.update(company.as_bytes());
    hasher.update(b"\0");
    hasher.update(incoming.connector.as_bytes());
    hasher.update(b"\0");
    hasher.update(incoming.conversation.as_bytes());
    hasher.update(b"\0");
    hasher.update(incoming.message.as_bytes());
    if let Some(edit) = incoming.edit {
        hasher.update(b"\0edit\0");
        hasher.update(edit.at.as_microsecond().to_string().as_bytes());
    }
    format!("conv:{}", hex::encode(hasher.finalize()))
}

/// Encode one verified [`Incoming`] message into its deterministic
/// `Nats-Msg-Id` and serialized [`InboundConversationMessage`] payload.
pub(crate) fn encode_incoming(
    company: &str,
    incoming: Incoming,
) -> Result<(String, Vec<u8>), ConnectorError> {
    let msg_id = message_id(company, &incoming);
    let payload = serde_json::to_vec(&InboundConversationMessage {
        company: company.to_owned(),
        incoming,
        visitor_trigger: None,
    })
    .map_err(|error| ConnectorError::new(error.to_string()))?;
    Ok((msg_id, payload))
}

/// Encode and durably publish one addressed company message onto
/// `INSTRUKT_CONVERSATIONS` with its deterministic `Nats-Msg-Id`, returning
/// only after the publisher confirms persistence.
pub(crate) fn retain_incoming(
    publisher: &dyn ConversationPublisher,
    company: &ProjectSlug,
    incoming: Incoming,
) -> Result<(), ConnectorError> {
    let (msg_id, payload) = encode_incoming(company.as_str(), incoming)?;
    blocking(|| publisher.publish(&msg_id, payload))
        .map_err(|error| ConnectorError::new(error.to_string()))
}

/// Provider-neutral fallback label used only when neither display enrichment
/// nor a connector-supplied fallback label is available.
const FALLBACK_CONVERSATION_LABEL: &str = "conversation";

/// The label that tells a conversation apart within its company's project. The
/// project names the company, so the title does not.
pub(super) fn conversation_title(
    display: Option<&ConversationDisplay>,
    fallback_label: Option<&str>,
    text: &str,
    attachments: &[Attachment],
) -> String {
    match display {
        Some(ConversationDisplay::Direct(name)) => {
            format!("DM {name}")
        }
        Some(ConversationDisplay::Channel(channel)) => {
            if !text.trim().is_empty() {
                let words = text.split_whitespace().collect::<Vec<_>>();
                let preview = words.iter().take(8).copied().collect::<Vec<_>>().join(" ");
                let shortened = words.len() > 8 || preview.chars().count() > 80;
                let preview = preview.chars().take(80).collect::<String>();
                format!(
                    "#{channel} · \"{preview}{}\"",
                    if shortened { "…" } else { "" }
                )
            } else if !attachments.is_empty() {
                let fallback = if attachments
                    .iter()
                    .any(|attachment| is_audio_media_type(&attachment.media_type))
                {
                    "voice message".to_owned()
                } else {
                    let clean = control_field(&attachments[0].name);
                    if clean.is_empty() {
                        "attachment".to_owned()
                    } else {
                        clean
                    }
                };
                let shortened = fallback.chars().count() > 80;
                let preview = fallback.chars().take(80).collect::<String>();
                format!(
                    "#{channel} · \"{preview}{}\"",
                    if shortened { "…" } else { "" }
                )
            } else {
                format!("#{channel} · \"\"")
            }
        }
        None => fallback_label
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .unwrap_or(FALLBACK_CONVERSATION_LABEL)
            .to_owned(),
    }
}

/// The title of a binding that has none recorded: the connector's name for the
/// session a whole company shares, a neutral label for one conversation.
pub(super) fn default_binding_title(scope: BindingScope, connector: &str) -> String {
    match scope {
        BindingScope::Company => connector.to_owned(),
        BindingScope::Conversation | BindingScope::Channel => {
            conversation_title(None, None, "", &[])
        }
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

#[cfg(test)]
mod tests {
    use instrukt_connector::{Attachment, ConversationDisplay};

    use super::conversation_title;

    fn attachment(name: &str, media_type: &str) -> Attachment {
        Attachment {
            id: "F1".into(),
            name: name.into(),
            media_type: media_type.into(),
            size: None,
            locator: None,
        }
    }

    #[test]
    fn channel_titles_render_typed_voice_file_and_empty_fallbacks() {
        let display = ConversationDisplay::Channel("ops".into());
        let cases = [
            conversation_title(
                Some(&display),
                Some("Slack thread"),
                "Please review the Q4 numbers",
                &[attachment("voice.m4a", "audio/mp4")],
            ),
            conversation_title(
                Some(&display),
                Some("Slack thread"),
                "   ",
                &[attachment("clip.ogg", "audio/ogg; codecs=opus")],
            ),
            conversation_title(
                Some(&display),
                Some("Slack thread"),
                "",
                &[attachment("invoice\n2026.pdf", "application/pdf")],
            ),
            conversation_title(Some(&display), Some("Slack thread"), "", &[]),
        ];
        insta::assert_snapshot!("channel-conversation-titles", cases.join("\n"));
    }

    #[test]
    fn fallback_titles_use_connector_label_or_neutral_default() {
        let cases = [
            conversation_title(None, Some("Teams chat"), "", &[]),
            conversation_title(None, Some("Slack thread"), "", &[]),
            conversation_title(None, None, "", &[]),
            conversation_title(None, Some("   "), "", &[]),
        ];
        insta::assert_snapshot!(
            cases.join("\n"),
            @"
        Teams chat
        Slack thread
        conversation
        conversation
        "
        );
    }
}
