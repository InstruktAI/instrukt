//! Wire payload for inbound company conversation messages, deterministic
//! JetStream message identity, connector demand discovery, and display titles.
use instrukt_connector::{Attachment, ConversationDisplay, Incoming};
use instrukt_core::config::{Admitted, ConfigError, DeclaredConnector};
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::_attachments::is_audio_media_type;
use super::_envelopes::control_field;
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
    attachments: &[Attachment],
) -> String {
    match display {
        Some(ConversationDisplay::Direct(name)) => {
            format!("{company} · DM with {name}")
        }
        Some(ConversationDisplay::Channel(channel)) => {
            if !text.trim().is_empty() {
                let words = text.split_whitespace().collect::<Vec<_>>();
                let preview = words.iter().take(8).copied().collect::<Vec<_>>().join(" ");
                let shortened = words.len() > 8 || preview.chars().count() > 80;
                let preview = preview.chars().take(80).collect::<String>();
                format!(
                    "{company} · #{channel} · \"{preview}{}\"",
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
                    "{company} · #{channel} · \"{preview}{}\"",
                    if shortened { "…" } else { "" }
                )
            } else {
                format!("{company} · #{channel} · \"\"")
            }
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
    fn channel_title_prefers_typed_text_over_attachment_fallback() {
        let display = ConversationDisplay::Channel("ops".into());
        let title = conversation_title(
            "acme",
            Some(&display),
            "Please review the Q4 numbers",
            &[attachment("voice.m4a", "audio/mp4")],
        );
        assert_eq!(title, "acme · #ops · \"Please review the Q4 numbers\"");
    }

    #[test]
    fn channel_title_uses_transcript_free_voice_fallback_for_audio_only() {
        let display = ConversationDisplay::Channel("ops".into());
        let title = conversation_title(
            "acme",
            Some(&display),
            "   ",
            &[attachment("clip.ogg", "audio/ogg; codecs=opus")],
        );
        assert_eq!(title, "acme · #ops · \"voice message\"");
    }

    #[test]
    fn channel_title_sanitizes_first_non_audio_attachment_name() {
        let display = ConversationDisplay::Channel("ops".into());
        let title = conversation_title(
            "acme",
            Some(&display),
            "",
            &[attachment("invoice\n2026.pdf", "application/pdf")],
        );
        assert_eq!(title, "acme · #ops · \"invoice 2026.pdf\"");
    }

    #[test]
    fn channel_title_preserves_empty_preview_without_text_or_attachments() {
        let display = ConversationDisplay::Channel("ops".into());
        assert_eq!(
            conversation_title("acme", Some(&display), "", &[]),
            "acme · #ops · \"\""
        );
    }
}
