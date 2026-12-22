//! Outbound Meta WhatsApp Business Cloud API operations:
//! - Startup phone-number & credential verification (`check_permissions`).
//! - Verified-destination free-form text replies (`answer`) with Markdown
//!   adaptation and typed `AnswerDisposition::ReplyWindowExpired` mapping for
//!   Meta Graph API error `131047`.
//! - Refusal and unavailable notices (`turn_away`, `unavailable_notice`).
//! - Best-effort native typing indicator / read receipt (`status`).

use instrukt_connector::{
    AnswerError, AnswerReceipt, ConnectorError, PermissionCheck, Place, RequestContext,
};
use serde::Deserialize;
use serde_json::json;
use url::Url;

use crate::_format::format_markdown_for_whatsapp;
use crate::_intake::parse_verified_destination;
use crate::_outside::{GRAPH_API_ORIGIN, parse_graph_error};
use crate::OutboundConfig;

#[derive(Deserialize)]
struct PhoneCheckResponse {
    id: Option<String>,
}

#[derive(Deserialize)]
struct SendMessageResponse {
    #[serde(default)]
    messages: Vec<SentMessageRef>,
}

#[derive(Deserialize)]
struct SentMessageRef {
    id: Option<String>,
}

fn messages_url(api_version: &str, phone_number_id: &str) -> Result<Url, ConnectorError> {
    Url::parse(&format!(
        "{GRAPH_API_ORIGIN}/{api_version}/{phone_number_id}/messages"
    ))
    .map_err(|_| ConnectorError::new("invalid Meta messages endpoint URL"))
}

pub(crate) async fn check_permissions(
    cfg: OutboundConfig<'_>,
) -> Result<PermissionCheck, ConnectorError> {
    let mut url = Url::parse(&format!(
        "{GRAPH_API_ORIGIN}/{}/{}",
        cfg.api_version, cfg.phone_number_id
    ))
    .map_err(|_| ConnectorError::new("invalid Meta phone number check URL"))?;
    url.query_pairs_mut()
        .append_pair("fields", "id,display_phone_number");

    let resp = cfg
        .transport
        .request_json(
            "phone.check",
            reqwest::Method::GET,
            &url,
            cfg.access_token,
            None,
        )
        .await?;

    if !(200..300).contains(&resp.status) {
        let err = parse_graph_error(resp.status, &resp.body);
        return Err(ConnectorError::new(format!(
            "WhatsApp permission check failed (HTTP {}): {}",
            err.status, err.message
        )));
    }

    let parsed: PhoneCheckResponse = serde_json::from_slice(&resp.body)
        .map_err(|_| ConnectorError::new("WhatsApp permission check returned malformed JSON"))?;
    if parsed.id.as_deref() != Some(cfg.phone_number_id) {
        return Err(ConnectorError::new(
            "WhatsApp permission check returned mismatched phone_number_id",
        ));
    }
    Ok(PermissionCheck::Ready)
}

pub(crate) async fn post_answer(
    cfg: OutboundConfig<'_>,
    conversation: &str,
    part: &str,
    context: RequestContext<'_>,
) -> Result<AnswerReceipt, AnswerError> {
    let dest = parse_verified_destination(
        cfg.canonical_registration,
        cfg.phone_number_id,
        conversation,
        context,
    )
    .map_err(AnswerError::new)?;

    let formatted = format_markdown_for_whatsapp(part);
    let body = if formatted.is_empty() {
        part.trim().to_owned()
    } else {
        formatted
    };
    if body.is_empty() {
        return Err(AnswerError::new("cannot send empty WhatsApp reply"));
    }

    let url = messages_url(cfg.api_version, cfg.phone_number_id)
        .map_err(|e| AnswerError::new(e.cause))?;
    let payload = json!({
        "messaging_product": "whatsapp",
        "recipient_type": "individual",
        "to": dest.wa_id,
        "type": "text",
        "text": {
            "preview_url": false,
            "body": body,
        },
    });

    let resp = cfg
        .transport
        .request_json(
            "messages.send",
            reqwest::Method::POST,
            &url,
            cfg.access_token,
            Some(&payload),
        )
        .await
        .map_err(|e| AnswerError::new(e.to_string()))?;

    if !(200..300).contains(&resp.status) {
        let err = parse_graph_error(resp.status, &resp.body);
        if err.is_window_expired() {
            return Err(AnswerError::reply_window_expired(format!(
                "WhatsApp 24-hour customer-service window closed (Meta error 131047): {}",
                err.message
            )));
        }
        return Err(AnswerError::new(format!(
            "WhatsApp reply failed (HTTP {}): {}",
            err.status, err.message
        )));
    }

    let message_id = serde_json::from_slice::<SendMessageResponse>(&resp.body)
        .ok()
        .and_then(|r| r.messages.into_iter().next())
        .and_then(|m| m.id);

    Ok(AnswerReceipt {
        message_id,
        posted_at: None,
    })
}

pub(crate) async fn post_plain_notice(
    cfg: OutboundConfig<'_>,
    conversation: &str,
    text: &str,
    context: RequestContext<'_>,
) -> Result<(), ConnectorError> {
    let dest = parse_verified_destination(
        cfg.canonical_registration,
        cfg.phone_number_id,
        conversation,
        context,
    )
    .map_err(ConnectorError::new)?;

    let body = text.trim();
    if body.is_empty() {
        return Ok(());
    }

    let url = messages_url(cfg.api_version, cfg.phone_number_id)?;
    let payload = json!({
        "messaging_product": "whatsapp",
        "recipient_type": "individual",
        "to": dest.wa_id,
        "type": "text",
        "text": {
            "preview_url": false,
            "body": body,
        },
    });

    let resp = cfg
        .transport
        .request_json(
            "messages.notice",
            reqwest::Method::POST,
            &url,
            cfg.access_token,
            Some(&payload),
        )
        .await?;

    if !(200..300).contains(&resp.status) {
        let err = parse_graph_error(resp.status, &resp.body);
        return Err(ConnectorError::new(format!(
            "WhatsApp notice failed (HTTP {}): {}",
            err.status, err.message
        )));
    }
    Ok(())
}

pub(crate) async fn post_typing_status(
    cfg: OutboundConfig<'_>,
    place: &Place,
    text: Option<&str>,
    context: RequestContext<'_>,
) -> Result<(), ConnectorError> {
    // Meta's typing indicator auto-expires after 25s or when a reply is sent;
    // there is no separate clear-typing endpoint.
    if text.is_none() {
        return Ok(());
    }
    if place.1.trim().is_empty() {
        return Ok(());
    }

    let _dest = parse_verified_destination(
        cfg.canonical_registration,
        cfg.phone_number_id,
        &place.0,
        context,
    )
    .map_err(ConnectorError::new)?;

    let url = messages_url(cfg.api_version, cfg.phone_number_id)?;
    let payload = json!({
        "messaging_product": "whatsapp",
        "status": "read",
        "message_id": place.1,
        "typing_indicator": {
            "type": "text",
        },
    });

    let resp = cfg
        .transport
        .request_json(
            "messages.typing",
            reqwest::Method::POST,
            &url,
            cfg.access_token,
            Some(&payload),
        )
        .await?;

    if !(200..300).contains(&resp.status) {
        let err = parse_graph_error(resp.status, &resp.body);
        return Err(ConnectorError::new(format!(
            "WhatsApp typing indicator failed (HTTP {}): {}",
            err.status, err.message
        )));
    }
    Ok(())
}
