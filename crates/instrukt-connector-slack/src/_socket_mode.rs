//! One single-shot native-async Socket Mode connection: `apps.connections.open`
//! and the WebSocket handshake through Slack's `hello` are judged by
//! `instrukt-outside::Gate` under the app token, using `slack-morphism`'s
//! `SlackEventCallbackBody`. This connector enforces `admits_socket`, scopes
//! handshake `?ticket=` log suppression, and retains events durably before
//! acking; `instrukt-outside` owns backoff and outage timing, and
//! `connector_host` owns reconnect scheduling and `ConnectionState::Failed`
//! reporting (see `project/instrukt/adr/0001-slack-socket-mode-transport`).
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use instrukt_connector::{ChannelNote, ConnectorError, Inbox, Incoming};
use instrukt_outside::{Attempted, Extent, Reason, Settings, Tried, Unavailable};
use serde_json::{Value, json};
use slack_morphism::prelude::SlackEventCallbackBody;
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};
use tracing::instrument::WithSubscriber as _;

use crate::_history::{changed, in_channel};
use crate::_outside::{socket_judgment, token_key};
use crate::{
    AddressEvidence, EDITED, LOG_TARGET, Me, SlackApi, WEB_API_TIMEOUT, addressed_sender,
    addressing_edit, admission, failed, slack_failed, ts_time,
};

type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Bound how long a WebSocket close handshake may stall shutdown.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

async fn close_bounded(stream: &mut WsStream) -> Result<(), String> {
    match tokio::time::timeout(CLOSE_TIMEOUT, stream.close(None)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(error.to_string()),
        Err(_) => Err("close timed out".into()),
    }
}

async fn send_cancellable(
    stream: &mut WsStream,
    message: Message,
    shutdown: &mut watch::Receiver<bool>,
) -> Result<bool, tokio_tungstenite::tungstenite::Error> {
    tokio::select! {
        _ = wait_shutdown(shutdown) => Ok(false),
        res = tokio::time::timeout(WEB_API_TIMEOUT, stream.send(message)) => match res {
            Ok(Ok(())) => Ok(true),
            Ok(Err(error)) => Err(error),
            Err(_) => Err(tokio_tungstenite::tungstenite::Error::Io(
                std::io::Error::new(std::io::ErrorKind::TimedOut, "Socket Mode write timed out"),
            )),
        }
    }
}

async fn wait_shutdown(shutdown: &mut watch::Receiver<bool>) {
    if *shutdown.borrow() {
        return;
    }
    while shutdown.changed().await.is_ok() {
        if *shutdown.borrow() {
            return;
        }
    }
}

/// Opens one Socket Mode WebSocket and waits for Slack's `hello`, judged as one
/// attempt of the outside gate under the app token. Never logs the URL/ticket.
async fn open_socket(
    api: &SlackApi,
    url: &str,
    shutdown: &mut watch::Receiver<bool>,
) -> Result<WsStream, ConnectorError> {
    instrukt_outside::http::ensure_crypto_provider();
    let key = token_key(&api.company, &api.connector, true).item("socket");
    let gate = &api.endpoint.gate;
    let attempted = gate
        .attempt_async(&key, &Settings::default(), || async {
            let judged = |error: tokio_tungstenite::tungstenite::Error| {
                // Never format the URL (which carries `?ticket=...`).
                let message = match &error {
                    tokio_tungstenite::tungstenite::Error::Http(resp) => {
                        format!("HTTP {}", resp.status().as_u16())
                    }
                    tokio_tungstenite::tungstenite::Error::Io(io_err) => io_err.to_string(),
                    tokio_tungstenite::tungstenite::Error::Tls(_) => "TLS handshake failed".into(),
                    _ => "WebSocket connection failed".into(),
                };
                match socket_judgment(&error, gate.now()) {
                    Some(unavailable) => Tried::Unavailable(unavailable, message),
                    None => Tried::Defect(message),
                }
            };
            // Suppress tracing/log-bridged events during the WebSocket handshake
            // so `tungstenite`'s trace log never writes the `?ticket=` URL.
            let connect = tokio_tungstenite::connect_async_tls_with_config(
                url,
                None,
                false,
                Some(Connector::Rustls(Arc::clone(&api.socket_tls))),
            )
            .with_subscriber(tracing::subscriber::NoSubscriber::default());
            let mut stream = tokio::select! {
                _ = wait_shutdown(shutdown) => {
                    return Tried::Defect("stopped before Socket Mode connected".into());
                }
                res = tokio::time::timeout(WEB_API_TIMEOUT, connect) => {
                    let reached_wire = matches!(
                        &res,
                        Ok(Ok(_)) | Ok(Err(tokio_tungstenite::tungstenite::Error::Http(_)))
                    );
                    if reached_wire {
                        api.endpoint
                            .meter
                            .record_connection_open(&api.call_key(), api.endpoint.meter.now());
                    }
                    match res {
                        Ok(Ok((stream, _))) => stream,
                        Ok(Err(error)) => return judged(error),
                        Err(_) => {
                            return Tried::Unavailable(
                                Unavailable {
                                    reason: Reason::TimedOut,
                                    extent: Extent::Scope,
                                    named: None,
                                },
                                "timed out connecting to Slack Socket Mode".into(),
                            );
                        }
                    }
                }
            };
            let deadline = tokio::time::Instant::now() + WEB_API_TIMEOUT;
            loop {
                tokio::select! {
                    _ = wait_shutdown(shutdown) => {
                        let _ = close_bounded(&mut stream).await;
                        return Tried::Defect("stopped before Slack's hello".into());
                    }
                    res = tokio::time::timeout_at(deadline, stream.next()) => {
                        match res {
                            Ok(Some(Ok(Message::Text(text)))) => {
                                let hello = serde_json::from_str::<Value>(text.as_str())
                                    .ok()
                                    .is_some_and(|envelope| envelope["type"].as_str() == Some("hello"));
                                if hello {
                                    return Tried::Done(stream);
                                }
                            }
                            Ok(Some(Ok(Message::Ping(payload)))) => {
                                match send_cancellable(&mut stream, Message::Pong(payload), shutdown).await {
                                    Ok(true) => {}
                                    Ok(false) => {
                                        let _ = close_bounded(&mut stream).await;
                                        return Tried::Defect("stopped before Slack's hello".into());
                                    }
                                    Err(error) => return judged(error),
                                }
                            }
                            Ok(Some(Ok(Message::Close(_)))) | Ok(None) => {
                                return Tried::Unavailable(
                                    Unavailable {
                                        reason: Reason::Unreachable,
                                        extent: Extent::Scope,
                                        named: None,
                                    },
                                    "Slack closed Socket Mode before hello".into(),
                                );
                            }
                            Ok(Some(Ok(_))) => {}
                            Ok(Some(Err(error))) => return judged(error),
                            Err(_) => {
                                let _ = close_bounded(&mut stream).await;
                                return Tried::Unavailable(
                                    Unavailable {
                                        reason: Reason::TimedOut,
                                        extent: Extent::Scope,
                                        named: None,
                                    },
                                    "no hello from Slack in time".into(),
                                );
                            }
                        }
                    }
                }
            }
        })
        .await;
    let cause = |error: Option<String>| match error {
        Some(error) => format!("Socket Mode connection: {error}"),
        None => "Socket Mode connection".into(),
    };
    match attempted {
        Attempted::Done(socket) => Ok(socket),
        Attempted::Defect(error) => Err(failed(cause(Some(error)))),
        Attempted::Wait { wait, error } => Err(ConnectorError::waiting(cause(error), wait)),
    }
}

/// One Socket Mode connection, from opening to its end. Opening is judged by
/// the outside gate; the session that follows ends with `Ok(())` on drop,
/// Slack disconnect, or `shutdown`, so `connector_host` owns reconnection
/// pacing and `ConnectionState::Failed`.
pub(crate) async fn session(
    api: &SlackApi,
    channel_agents: &BTreeSet<String>,
    inbox: Arc<dyn Inbox>,
    mut shutdown: watch::Receiver<bool>,
) -> Result<(), ConnectorError> {
    if *shutdown.borrow() {
        return Ok(());
    }
    let url = tokio::select! {
        _ = wait_shutdown(&mut shutdown) => return Ok(()),
        res = api.connection_url() => res.map_err(slack_failed)?,
    };
    let me = tokio::select! {
        _ = wait_shutdown(&mut shutdown) => return Ok(()),
        res = api.identity() => res.map_err(slack_failed)?,
    };
    let mut stream = open_socket(api, &url, &mut shutdown).await?;
    if *shutdown.borrow() {
        let _ = close_bounded(&mut stream).await;
        return Ok(());
    }
    let connected_inbox = Arc::clone(&inbox);
    let _ = tokio::task::spawn_blocking(move || connected_inbox.connected()).await;
    tracing::info!(target: LOG_TARGET, event = "connector_connected", company = %api.company, connector = %api.connector);
    let disconnected = |cause: &str| {
        tracing::info!(target: LOG_TARGET, event = "connector_disconnected", company = %api.company, connector = %api.connector, cause);
    };
    let mut unretained = false;
    loop {
        let frame = tokio::select! {
            _ = wait_shutdown(&mut shutdown) => {
                if let Err(error) = close_bounded(&mut stream).await {
                    tracing::debug!(target: LOG_TARGET, event = "connector_close_unsent", company = %api.company, connector = %api.connector, %error);
                }
                return Ok(());
            }
            next = stream.next() => match next {
                Some(Ok(message)) => message,
                Some(Err(error)) => {
                    disconnected(&format!("Socket Mode connection dropped: {error}"));
                    return Ok(());
                }
                None => return Ok(()),
            }
        };
        let text = match frame {
            Message::Text(text) => text,
            Message::Ping(payload) => {
                match send_cancellable(&mut stream, Message::Pong(payload), &mut shutdown).await {
                    Ok(true) => continue,
                    Ok(false) => {
                        let _ = close_bounded(&mut stream).await;
                        return Ok(());
                    }
                    Err(error) => {
                        disconnected(&format!("Socket Mode pong failed: {error}"));
                        return Ok(());
                    }
                }
            }
            Message::Close(_) => return Ok(()),
            _ => continue,
        };
        let Ok(envelope) = serde_json::from_str::<Value>(text.as_str()) else {
            continue;
        };
        match envelope.get("type").and_then(Value::as_str) {
            Some("hello") => continue,
            Some("disconnect") => return Ok(()),
            _ => {}
        }
        let Some(envelope_id) = envelope.get("envelope_id").and_then(Value::as_str) else {
            continue;
        };
        // Parse synchronously, then run synchronous SQLite retention on the
        // blocking pool while preserving strict retain-before-ack ordering.
        let retained = if envelope.get("type").and_then(Value::as_str) == Some("events_api") {
            match envelope.pointer("/payload/event") {
                Some(event) if event.get("type").and_then(Value::as_str) == Some("team_join") => {
                    match joined_member(&me, event) {
                        Some(member) => {
                            let join_inbox = Arc::clone(&inbox);
                            match tokio::task::spawn_blocking(move || {
                                join_inbox.member_joined(&member)
                            })
                            .await
                            {
                                Ok(recorded) => recorded.map_err(|error| error.to_string()),
                                Err(error) => Err(format!("join recording task failed: {error}")),
                            }
                        }
                        None => Ok(()),
                    }
                }
                // A message that addresses the agent in a channel arrives as an
                // `app_mention` of its own.
                Some(raw_event) if in_channel(raw_event) => {
                    match changed(raw_event, &me, channel_agents) {
                        Some(note) => record_change(&inbox, note).await,
                        None => Ok(()),
                    }
                }
                Some(raw_event) => {
                    match serde_json::from_value::<SlackEventCallbackBody>(raw_event.clone())
                        .map_err(|error| error.to_string())
                        .and_then(|event| receive(&api.connector, &me, raw_event, event))
                    {
                        Ok(Some(incoming)) => {
                            let retain_inbox = Arc::clone(&inbox);
                            match tokio::task::spawn_blocking(move || retain_inbox.retain(incoming))
                                .await
                            {
                                Ok(Ok(())) => Ok(()),
                                Ok(Err(error)) => Err(error.to_string()),
                                Err(error) => Err(format!("retention task failed: {error}")),
                            }
                        }
                        Ok(None) => Ok(()),
                        Err(error) => Err(error),
                    }
                }
                None => Ok(()),
            }
        } else {
            Ok(())
        };
        match retained {
            Ok(()) => {
                let ack_json = json!({ "envelope_id": envelope_id }).to_string();
                match send_cancellable(&mut stream, Message::Text(ack_json.into()), &mut shutdown)
                    .await
                {
                    Ok(true) => {}
                    Ok(false) => {
                        let _ = close_bounded(&mut stream).await;
                        return Ok(());
                    }
                    Err(error) => {
                        disconnected(&format!("Socket Mode acknowledgement: {error}"));
                        return Ok(());
                    }
                }
                if unretained {
                    let recovered_inbox = Arc::clone(&inbox);
                    let _ = tokio::task::spawn_blocking(move || recovered_inbox.connected()).await;
                    unretained = false;
                }
            }
            Err(error) => {
                tracing::warn!(target: LOG_TARGET, event = "connector_message_unretained", company = %api.company, connector = %api.connector, %error);
                let unretained_inbox = Arc::clone(&inbox);
                let message =
                    format!("an event could not be retained and awaits Slack's retry: {error}");
                let _ = tokio::task::spawn_blocking(move || unretained_inbox.unretained(&message))
                    .await;
                unretained = true;
            }
        }
    }
}

/// Hand `note` to the host, returning once it is durably recorded.
async fn record_change(inbox: &Arc<dyn Inbox>, note: ChannelNote) -> Result<(), String> {
    let inbox = Arc::clone(inbox);
    match tokio::task::spawn_blocking(move || inbox.channel_changed(note)).await {
        Ok(recorded) => recorded.map_err(|error| error.to_string()),
        Err(error) => Err(format!("change recording task failed: {error}")),
    }
}

/// The Slack id of the person a `team_join` notice reports, when the record it
/// carries shows one of the company's own.
fn joined_member(me: &Me, event: &Value) -> Option<String> {
    let record = event.get("user")?;
    admission(record, me)?;
    record.get("id")?.as_str().map(str::to_owned)
}

/// The addressed Events API message: a mention in a
/// channel or a direct message, as first written or as edited; none for
/// anything else. Slack reports an edited mention as another `app_mention`
/// that carries `edited`, and an edited direct message as a `message_changed`
/// record around the message as it now stands. Nothing here waits on the
/// network.
///
/// `raw_event` is passed alongside `SlackEventCallbackBody` because
/// `slack_morphism::SlackFile` omits `size` and `subtype` (including
/// `subtype: "slack_audio"`), so round-tripping through `SlackEventCallbackBody`
/// would strip attachment metadata needed for voice classification and caps.
pub(crate) fn receive(
    connector: &str,
    me: &Me,
    raw_event: &Value,
    event: SlackEventCallbackBody,
) -> Result<Option<Incoming>, String> {
    let parsed = match event {
        SlackEventCallbackBody::Unknown(raw) => raw,
        event => serde_json::to_value(event).map_err(|error| error.to_string())?,
    };
    let changed = (raw_event.get("subtype").and_then(Value::as_str) == Some("message_changed"))
        .then(|| raw_event.get("message"))
        .flatten();
    // Slack sends the same record when it adds a link preview.
    if changed.is_some_and(|message| message.get(EDITED).is_none()) {
        return Ok(None);
    }
    let record = changed.unwrap_or(raw_event);
    let field = |name: &str| {
        record
            .get(name)
            .or_else(|| raw_event.get(name))
            .and_then(Value::as_str)
            .or_else(|| parsed.get(name).and_then(Value::as_str))
    };
    let (Some(channel), Some(ts)) = (field("channel"), field("ts")) else {
        return Ok(None);
    };
    let evidence = match field("type") {
        Some("app_mention") => AddressEvidence::LiveAppMention,
        Some("message") if field("channel_type") == Some("im") => {
            AddressEvidence::LiveDirectMessage
        }
        _ => return Ok(None),
    };
    let Some(sender) = addressed_sender(record, me, evidence) else {
        return Ok(None);
    };
    let thread = match evidence {
        AddressEvidence::LiveAppMention => Some(field("thread_ts").unwrap_or(ts)),
        AddressEvidence::LiveDirectMessage => None,
        AddressEvidence::HistoryDirectMessage | AddressEvidence::HistoryChannelOrThread => {
            unreachable!("live receive only classifies live address evidence")
        }
    };
    let is_direct = thread.is_none();
    let incoming = Incoming {
        connector: connector.to_owned(),
        conversation: match thread {
            Some(thread) => format!("{channel}/{thread}"),
            None => channel.to_owned(),
        },
        message: ts.to_owned(),
        sender: sender.to_owned(),
        sender_display: None,
        written_at: ts_time(ts).ok_or("message without a valid time")?,
        text: field("text").unwrap_or_default().to_owned(),
        is_direct,
        thread: thread.map(str::to_owned),
        attachments: crate::_files::extract_attachments(record),
        registration: None,
        reply_reference: None,
        edit: addressing_edit(record)?,
        channel: thread.map(|_| channel.to_owned()),
    };
    Ok(Some(incoming))
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use slack_morphism::prelude::SlackEventCallbackBody;

    use super::receive;
    use crate::{Me, ts_time};
    use instrukt_connector::{Edit, Incoming};

    fn me() -> Me {
        Me {
            user: "UAGENT".into(),
            bot: Some("BAGENT".into()),
            team: "T1".into(),
        }
    }

    #[test]
    fn receive_admits_newly_written_dm_subtypes() {
        for subtype in ["file_share", "me_message", "thread_broadcast"] {
            let raw = json!({
                "type": "message",
                "subtype": subtype,
                "channel": "D1",
                "channel_type": "im",
                "user": "U1",
                "text": "hello",
                "ts": "1700000001.000100"
            });
            let body: SlackEventCallbackBody = serde_json::from_value(raw.clone()).unwrap();
            let incoming = receive("slack", &me(), &raw, body).unwrap();
            assert!(incoming.is_some(), "expected {subtype} DM to be admitted");
        }
    }

    fn received(raw: serde_json::Value) -> Incoming {
        let body: SlackEventCallbackBody = serde_json::from_value(raw.clone()).unwrap();
        receive("slack", &me(), &raw, body).unwrap().unwrap()
    }

    #[test]
    fn receive_carries_an_edited_app_mention_as_an_edit_of_its_message() {
        let incoming = received(json!({
            "type": "app_mention",
            "channel": "C1",
            "user": "U1",
            "text": "<@UAGENT> edited",
            "ts": "1700000001.000300",
            "edited": {"user": "U1", "ts": "1700000002.000000"}
        }));
        assert_eq!(incoming.message, "1700000001.000300");
        assert_eq!(
            incoming.edit,
            Some(Edit {
                at: ts_time("1700000002.000000").unwrap(),
                addressed: true
            })
        );
    }

    #[test]
    fn receive_reads_an_edited_direct_message_out_of_its_change_record() {
        let incoming = received(json!({
            "type": "message",
            "subtype": "message_changed",
            "channel": "D1",
            "channel_type": "im",
            "ts": "1700000002.000100",
            "message": {
                "type": "message",
                "user": "U1",
                "text": "edited dm",
                "ts": "1700000001.000504",
                "edited": {"user": "U1", "ts": "1700000002.000000"}
            }
        }));
        assert_eq!(incoming.message, "1700000001.000504");
        assert_eq!(incoming.text, "edited dm");
        assert_eq!(
            incoming.edit.map(|edit| edit.at),
            ts_time("1700000002.000000")
        );
    }

    #[test]
    fn receive_preserves_file_size_and_slack_audio_subtype_from_raw_event() {
        let raw = json!({
            "type": "message",
            "subtype": "file_share",
            "channel": "D1",
            "channel_type": "im",
            "user": "U1",
            "text": "",
            "ts": "1700000001.000400",
            "files": [
                {
                    "id": "FVOICE",
                    "name": "clip.m4a",
                    "subtype": "slack_audio",
                    "mimetype": "video/mp4",
                    "size": 12345,
                    "url_private_download": "https://files.slack.com/files-pri/T1-FVOICE/download/clip.m4a"
                }
            ]
        });
        let body: SlackEventCallbackBody = serde_json::from_value(raw.clone()).unwrap();
        let incoming = receive("slack", &me(), &raw, body).unwrap().unwrap();
        assert_eq!(incoming.attachments.len(), 1);
        assert_eq!(incoming.attachments[0].id, "FVOICE");
        assert_eq!(incoming.attachments[0].media_type, "audio/mp4");
        assert_eq!(incoming.attachments[0].size, Some(12345));
    }

    fn assert_receive_excluded(raw: serde_json::Value) {
        let body: SlackEventCallbackBody = serde_json::from_value(raw.clone()).unwrap();
        assert!(
            receive("slack", &me(), &raw, body).unwrap().is_none(),
            "expected event to be excluded: {raw}"
        );
    }

    #[test]
    fn receive_excludes_self_app_mention() {
        assert_receive_excluded(json!({
            "type": "app_mention",
            "channel": "C1",
            "user": "UAGENT",
            "text": "<@UAGENT> self mention",
            "ts": "1700000001.000500"
        }));
    }

    #[test]
    fn receive_excludes_bot_app_mention() {
        assert_receive_excluded(json!({
            "type": "app_mention",
            "channel": "C1",
            "user": "U1",
            "bot_id": "BOTHER",
            "text": "<@UAGENT> bot mention",
            "ts": "1700000001.000501"
        }));
    }

    #[test]
    fn receive_excludes_empty_sender_app_mention() {
        assert_receive_excluded(json!({
            "type": "app_mention",
            "channel": "C1",
            "user": "",
            "text": "<@UAGENT> empty sender",
            "ts": "1700000001.000502"
        }));
    }

    #[test]
    fn receive_excludes_bare_channel_message() {
        assert_receive_excluded(json!({
            "type": "message",
            "channel": "C1",
            "channel_type": "channel",
            "user": "U1",
            "text": "<@UAGENT> bare channel message",
            "ts": "1700000001.000503"
        }));
    }

    #[test]
    fn receive_excludes_a_link_preview_added_to_a_direct_message() {
        assert_receive_excluded(json!({
            "type": "message",
            "subtype": "message_changed",
            "channel": "D1",
            "channel_type": "im",
            "ts": "1700000002.000100",
            "message": {
                "type": "message",
                "user": "U1",
                "text": "https://example.com",
                "ts": "1700000001.000504",
                "attachments": [{"title": "Example"}]
            }
        }));
    }
}
