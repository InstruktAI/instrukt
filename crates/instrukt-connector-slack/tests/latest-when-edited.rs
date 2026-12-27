//! Loopback HTTP tests for what the Slack history says about an edited message:
//! whether it was the latest, or why the reads do not tell.

use std::error::Error;
use std::sync::Arc;
use std::time::Instant;

#[path = "support/secrets.rs"]
mod secrets;

use instrukt_connector::{ConnectorError, Declared, Kind, RequestContext};
use instrukt_connector_slack::{API_URL_SETTING, SlackEndpoint, SlackKind};
use instrukt_outside::{CallMeter, Gate, Report};
use jiff::Timestamp;
use secrets::StaticSecrets;
use serde_json::{Value, json};
use tiny_http::{Header, Response, Server};

type TestResult = Result<(), Box<dyn Error>>;

const EDITED: &str = "1700000001.000100";

/// Whether [`EDITED`] was the latest at the top of a channel when it was
/// edited 100 seconds later, with every history read answered by `history`.
async fn latest(history: Value) -> Result<Result<bool, ConnectorError>, Box<dyn Error>> {
    let server = Server::http("127.0.0.1:0").map_err(|err| -> Box<dyn Error> { err })?;
    let url = format!("http://{}/api", server.server_addr());
    std::thread::spawn(move || {
        for req in server.incoming_requests() {
            let body = if req.url().starts_with("/api/auth.test") {
                json!({"ok": true, "user_id": "UBOT", "team_id": "T1"})
            } else {
                history.clone()
            };
            let mut response = Response::from_string(body.to_string());
            if let Ok(header) = Header::from_bytes("Content-Type", "application/json") {
                response = response.with_header(header);
            }
            let _ = req.respond(response);
        }
    });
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
    Ok(slack
        .latest_when_edited(
            &format!("C1:{EDITED}"),
            EDITED,
            Timestamp::from_second(1_700_000_101)?,
            RequestContext::default(),
        )
        .await)
}

fn said(ts: &str) -> Value {
    json!({"ts": ts, "user": "U1", "text": "Hello"})
}

#[tokio::test]
async fn a_later_message_is_an_answer() -> TestResult {
    let history = json!({"ok": true, "messages": [said("1700000050.000100"), said(EDITED)]});
    assert_eq!(latest(history).await?, Ok(false));
    Ok(())
}

#[tokio::test]
async fn a_listing_without_the_message_is_an_error_that_is_not_waited_out() -> TestResult {
    let error = latest(json!({"ok": true, "messages": []})).await?.err();
    assert_eq!(error.map(|error| error.wait), Some(None));
    Ok(())
}

#[tokio::test]
async fn a_listing_past_the_page_bound_is_an_error_that_is_not_waited_out() -> TestResult {
    let history = json!({
        "ok": true,
        "messages": [said(EDITED)],
        "response_metadata": {"next_cursor": "more"}
    });
    let error = latest(history).await?.err();
    assert_eq!(error.map(|error| error.wait), Some(None));
    Ok(())
}
