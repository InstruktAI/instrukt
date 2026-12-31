//! What the connector posts for one person alone stays out of what it later
//! reads for the agent, over a loopback Slack that keeps its messages.

use std::error::Error;
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[path = "support/secrets.rs"]
mod secrets;

use instrukt_connector::{
    ContextDecision, ContextSelector, Declared, EarlierFact, Kind, RequestContext,
};
use instrukt_connector_slack::{API_URL_SETTING, SlackEndpoint, SlackKind};
use instrukt_outside::{CallMeter, Gate, Report};
use jiff::Timestamp;
use secrets::StaticSecrets;
use serde_json::{Value, json};
use tiny_http::{Header, Response, Server};

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

/// The messages of one direct conversation, oldest first.
type Messages = Arc<Mutex<Vec<Value>>>;

fn say(messages: &Messages, text: &str, metadata: &Value) -> Option<String> {
    let mut messages = messages.lock().ok()?;
    let ts = format!("170000000{}.000100", messages.len() + 1);
    messages.push(json!({"ts": ts, "user": "UBOT", "text": text, "metadata": metadata}));
    Some(ts)
}

/// Slack as the connector meets it: a post is kept with its metadata, and a
/// history tells of metadata only when it is asked to.
fn answer(messages: &Messages, url: &str, body: &str) -> Option<Value> {
    if url.starts_with("/api/chat.postMessage") {
        let post: Value = serde_json::from_str(body).ok()?;
        let ts = say(messages, post["text"].as_str()?, &post["metadata"])?;
        return Some(json!({"ok": true, "channel": "D1", "ts": ts}));
    }
    if !url.starts_with("/api/conversations.history") {
        return Some(json!({"ok": true, "user_id": "UBOT", "team_id": "T1"}));
    }
    let mut history = messages.lock().ok()?.clone();
    history.reverse();
    if !url.contains("include_all_metadata=true") {
        for message in &mut history {
            message.as_object_mut()?.remove("metadata");
        }
    }
    Some(json!({"ok": true, "messages": history}))
}

fn slack(messages: &Messages) -> TestResult<String> {
    let server = Server::http("127.0.0.1:0").map_err(|err| -> Box<dyn Error> { err })?;
    let url = format!("http://{}/api", server.server_addr());
    let messages = Arc::clone(messages);
    std::thread::spawn(move || {
        for mut request in server.incoming_requests() {
            let mut body = String::new();
            let _ = request.as_reader().read_to_string(&mut body);
            let reply = answer(&messages, request.url(), &body)
                .unwrap_or_else(|| json!({"ok": false, "error": "invalid_arguments"}));
            let mut response = Response::from_string(reply.to_string());
            if let Ok(header) = Header::from_bytes("Content-Type", "application/json") {
                response = response.with_header(header);
            }
            let _ = request.respond(response);
        }
    });
    Ok(url)
}

/// Takes every message it is offered.
struct Everything;

impl ContextSelector for Everything {
    fn set_limit(&mut self, _: usize) {}
    fn consider(&mut self, _: &EarlierFact<'_>) -> ContextDecision {
        ContextDecision::Take
    }
}

#[tokio::test]
async fn a_private_direct_message_accompanies_no_later_message() -> TestResult {
    let messages = Messages::default();
    let url = slack(&messages)?;
    let endpoint = SlackEndpoint::from_lookup_metered(
        &|key| (key == API_URL_SETTING).then(|| url.clone()),
        Gate::new(
            Arc::new(Timestamp::now),
            Arc::new(Instant::now),
            Report::to(|_| {}),
        ),
        CallMeter::new(),
        "company.message",
    )?;
    let mut declared = Declared::default();
    declared.insert_text("app_token", "${APP}");
    declared.insert_text("bot_token", "${BOT}");
    let slack = SlackKind::new(endpoint).open("acme", "slack", &declared, &StaticSecrets)?;

    say(&messages, "Before the link", &Value::Null);
    slack
        .direct_message("U1", "Your own link", RequestContext::default())
        .await
        .map_err(|error| format!("{error:?}"))?;
    say(&messages, "After the link", &Value::Null);
    let captured = slack
        .capture(
            "D1",
            "1700000009.000100",
            "Go on",
            RequestContext::default(),
            &mut Everything,
        )
        .await?;

    assert_eq!(messages.lock().map_err(|e| e.to_string())?.len(), 3);
    let read: Vec<&str> = captured
        .selected_newest_first
        .iter()
        .map(|earlier| earlier.text.as_str())
        .collect();
    assert_eq!(read, ["After the link", "Before the link"]);
    Ok(())
}
