//! Retained local consumer dispatching persisted website chat replies
//! (`company.website_chat.reply_posted`) inside `instrukt run`: pushes to live
//! SSE streams when connected or falls back to late-reply email delivery via
//! `CompanyPorts::deliver_website_chat_reply`.

use std::sync::Arc;

use instrukt_core::home::Home;
use jiff::Timestamp;
use serde_json::{Value, json};

use super::{Consumer, Interest, ReactionError};
use crate::events::{EventEnvelope, HomeKind, ReferenceKind, TypePattern, WebsiteChatReplyPosted};
use crate::interfaces::CompanyPorts;
use crate::transport::EventScope;

pub(crate) const WEBSITE_CHAT_REPLY_CONSUMER: &str = "website-chat-reply";

pub(crate) fn consumer(
    home: &Home,
    company: Option<Arc<dyn CompanyPorts>>,
) -> Result<Consumer, crate::events::TypePatternError> {
    let home = home.clone();
    Ok(Consumer {
        name: WEBSITE_CHAT_REPLY_CONSUMER.into(),
        interest: Interest {
            patterns: vec![TypePattern::parse(WebsiteChatReplyPosted::EVENT_TYPE)?],
            own_computer_only: true,
            external_on_reacting: false,
            subject_kinds: vec![ReferenceKind::Conversation],
            home_kinds: vec![HomeKind::Company],
        },
        scopes: vec![EventScope::Local],
        reaction: Arc::new(move |event, now| react(&home, company.as_deref(), event, now)),
    })
}

fn react(
    home: &Home,
    company: Option<&dyn CompanyPorts>,
    event: &EventEnvelope,
    now: Timestamp,
) -> Result<Value, ReactionError> {
    if event.event_type != WebsiteChatReplyPosted::EVENT_TYPE {
        return Ok(json!({ "ignored": event.event_type }));
    }
    let fact: WebsiteChatReplyPosted = serde_json::from_value(Value::Object(event.data.clone()))
        .map_err(|error| ReactionError {
            stage: WEBSITE_CHAT_REPLY_CONSUMER.into(),
            detail: format!("invalid {} payload: {error}", event.event_type),
        })?;
    let Some(ports) = company else {
        return Err(ReactionError {
            stage: WEBSITE_CHAT_REPLY_CONSUMER.into(),
            detail: "company ports unavailable for website chat reply delivery".into(),
        });
    };
    ports
        .deliver_website_chat_reply(
            home,
            &fact.company,
            &fact.connector,
            &fact.conversation,
            fact.seq,
            now,
        )
        .map_err(|error| ReactionError {
            stage: WEBSITE_CHAT_REPLY_CONSUMER.into(),
            detail: error.0,
        })?;
    Ok(json!({
        "delivered": true,
        "company": fact.company.as_str(),
        "connector": fact.connector,
        "conversation": fact.conversation,
        "seq": fact.seq,
    }))
}
