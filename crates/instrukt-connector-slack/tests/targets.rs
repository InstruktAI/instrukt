//! Loopback HTTP tests for Slack member listing, channel listing, and target
//! resolution (`TargetKind::Direct { recipient }` vs `TargetKind::Channel` for
//! `Connector::direct_message` vs `Connector::answer`).

use std::error::Error;
use std::sync::Arc;
use std::time::Instant;

#[path = "support/secrets.rs"]
mod secrets;

use instrukt_connector::{
    Connector, ConnectorError, Declared, Kind, RequestContext, TargetKind, TargetSpec,
};
use instrukt_connector_slack::{API_URL_SETTING, SlackEndpoint, SlackKind};
use instrukt_outside::{CallMeter, Gate, Report};
use jiff::Timestamp;
use secrets::StaticSecrets;
use serde_json::json;
use tiny_http::{Header, Response, Server};

type TestResult = Result<(), Box<dyn Error>>;

fn spawn_slack_stub() -> Result<(String, std::thread::JoinHandle<()>), Box<dyn Error>> {
    let server = Server::http("127.0.0.1:0").map_err(|err| -> Box<dyn Error> { err })?;
    let url = format!("http://{}/api", server.server_addr());
    let handle = std::thread::spawn(move || {
        for req in server.incoming_requests() {
            let path = req.url().to_owned();
            let body = if path.starts_with("/api/auth.test") {
                json!({"ok": true, "user_id": "UBOT", "team_id": "T1"})
            } else if path.starts_with("/api/users.lookupByEmail")
                || path.starts_with("/api/users.info")
            {
                json!({
                    "ok": true,
                    "user": {
                        "id": "UALICE",
                        "team_id": "T1",
                        "deleted": false,
                        "is_bot": false,
                        "is_restricted": false,
                        "is_ultra_restricted": false,
                        "is_stranger": false,
                        "is_admin": true,
                        "real_name": "Alice Admin",
                        "profile": {
                            "display_name": "Alice",
                            "email": "alice@acme.test"
                        }
                    }
                })
            } else if path.starts_with("/api/users.conversations") {
                json!({
                    "ok": true,
                    "channels": [
                        {"id": "CKNOW", "name": "knowledge", "is_private": false, "is_archived": false}
                    ],
                    "response_metadata": {"next_cursor": ""}
                })
            } else if path.starts_with("/api/conversations.info") && path.contains("channel=D123") {
                json!({
                    "ok": true,
                    "channel": {
                        "id": "D123",
                        "is_im": true,
                        "is_archived": false,
                        "user": "UALICE"
                    }
                })
            } else if path.starts_with("/api/conversations.info") && path.contains("channel=CKNOW")
            {
                json!({
                    "ok": true,
                    "channel": {
                        "id": "CKNOW",
                        "name": "knowledge",
                        "is_im": false,
                        "is_member": true,
                        "is_archived": false
                    }
                })
            } else {
                json!({"ok": false, "error": format!("unexpected path: {path}")})
            };
            let mut response = Response::from_string(body.to_string());
            if let Ok(header) = Header::from_bytes("Content-Type", "application/json") {
                response = response.with_header(header);
            }
            let _ = req.respond(response);
        }
    });
    Ok((url, handle))
}

fn open_slack(url: String) -> Result<Box<dyn Connector>, Box<dyn Error>> {
    let gate = Gate::new(
        Arc::new(Timestamp::now),
        Arc::new(Instant::now),
        Report::to(|_| {}),
    );
    let meter = CallMeter::new();
    let endpoint = SlackEndpoint::from_lookup_metered(
        &|key| (key == API_URL_SETTING).then(|| url.clone()),
        gate,
        meter,
        "company.message",
    )?;
    let kind = SlackKind::new(endpoint);
    let mut declared = Declared::default();
    declared.insert_text("app_token", "${APP}");
    declared.insert_text("bot_token", "${BOT}");
    Ok(kind.open("acme", "slack", &declared, &StaticSecrets)?)
}

#[tokio::test]
async fn resolve_target_populates_recipient_for_direct_targets_and_none_for_channels() -> TestResult
{
    let (url, _server) = spawn_slack_stub()?;
    let connector = open_slack(url)?;

    let by_email = connector
        .resolve_target(
            &TargetSpec::parse("alice@acme.test")?,
            RequestContext::default(),
        )
        .await?;
    assert_eq!(by_email.conversation, "UALICE");
    assert_eq!(
        by_email.kind,
        TargetKind::Direct {
            recipient: "UALICE".into()
        }
    );
    assert_eq!(by_email.display, "alice@acme.test");

    let by_dm = connector
        .resolve_target(&TargetSpec::parse("D123")?, RequestContext::default())
        .await?;
    assert_eq!(by_dm.conversation, "D123");
    assert_eq!(
        by_dm.kind,
        TargetKind::Direct {
            recipient: "UALICE".into()
        }
    );

    let by_threaded_dm = connector
        .resolve_target(
            &TargetSpec::parse("D123/1700000000.000100")?,
            RequestContext::default(),
        )
        .await?;
    assert_eq!(by_threaded_dm.conversation, "D123/1700000000.000100");
    assert_eq!(
        by_threaded_dm.kind,
        TargetKind::Direct {
            recipient: "UALICE".into()
        }
    );

    let by_channel_name = connector
        .resolve_target(&TargetSpec::parse("#knowledge")?, RequestContext::default())
        .await?;
    assert_eq!(by_channel_name.conversation, "CKNOW");
    assert_eq!(by_channel_name.kind, TargetKind::Channel);

    let by_channel_id = connector
        .resolve_target(&TargetSpec::parse("CKNOW")?, RequestContext::default())
        .await?;
    assert_eq!(by_channel_id.conversation, "CKNOW");
    assert_eq!(by_channel_id.kind, TargetKind::Channel);

    Ok(())
}

struct StopOnDrop(Arc<Server>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.unblock();
    }
}

async fn list_from_stub<T>(
    handler: impl Fn(&str) -> Option<serde_json::Value> + Send + 'static,
    list: impl AsyncFnOnce(Box<dyn Connector>) -> Result<T, ConnectorError>,
) -> Result<T, Box<dyn Error>> {
    let server = Arc::new(Server::http("127.0.0.1:0").map_err(|err| -> Box<dyn Error> { err })?);
    let connector = open_slack(format!("http://{}/api", server.server_addr()))?;
    let content_type = Header::from_bytes("Content-Type", "application/json")
        .map_err(|()| "invalid Slack fixture content type")?;
    let stop = StopOnDrop(Arc::clone(&server));
    let worker = tokio::task::spawn_blocking(move || {
        let mut outcome = Ok(());
        for req in server.incoming_requests() {
            let path = req.url().to_owned();
            let body = handler(&path).unwrap_or_else(|| {
                // A request spends allowance even if the connector ignores its response.
                outcome = Err(format!("unexpected Slack request: {path}"));
                json!({"ok": false, "error": "unexpected_request"})
            });
            let response =
                Response::from_string(body.to_string()).with_header(content_type.clone());
            req.respond(response)
                .map_err(|err| format!("writing Slack response for {path}: {err}"))?;
        }
        outcome
    });
    let result = list(connector).await;
    drop(stop);
    worker.await??;
    Ok(result?)
}

#[tokio::test]
async fn list_members_paginates_filters_normalizes_and_skips_channel_api() -> TestResult {
    let handler = |path: &str| {
        let body = if path.starts_with("/api/auth.test") {
            json!({"ok": true, "user_id": "UBOT", "team_id": "T1"})
        } else if path.starts_with("/api/users.list") && !path.contains("cursor=p2") {
            json!({
                "ok": true,
                "members": [
                    {
                        "id": "UBOB",
                        "team_id": "T1",
                        "deleted": false,
                        "is_bot": false,
                        "is_restricted": false,
                        "is_ultra_restricted": false,
                        "is_admin": false,
                        "real_name": "Bob Builder",
                        "profile": {"display_name": "Bob", "email": "bob@acme.test"}
                    },
                    {
                        "id": "UBOT2",
                        "team_id": "T1",
                        "deleted": false,
                        "is_bot": true,
                        "is_restricted": false,
                        "is_ultra_restricted": false,
                        "real_name": "Deploy Bot",
                        "profile": {"display_name": "Deploy", "email": "bot@acme.test"}
                    },
                    {
                        "id": "USLACKBOT",
                        "team_id": "T1",
                        "deleted": false,
                        "is_bot": false,
                        "is_restricted": false,
                        "is_ultra_restricted": false,
                        "real_name": "Slackbot",
                        "profile": {"display_name": "Slackbot"}
                    },
                    {
                        "id": "UDELETED",
                        "team_id": "T1",
                        "deleted": true,
                        "is_bot": false,
                        "is_restricted": false,
                        "is_ultra_restricted": false,
                        "real_name": "Former",
                        "profile": {"display_name": "Former", "email": "gone@acme.test"}
                    },
                    {
                        "id": "UGUEST",
                        "team_id": "T1",
                        "deleted": false,
                        "is_bot": false,
                        "is_restricted": true,
                        "is_ultra_restricted": false,
                        "real_name": "Guest",
                        "profile": {"display_name": "Guest", "email": "guest@acme.test"}
                    }
                ],
                "response_metadata": {"next_cursor": "p2"}
            })
        } else if path.starts_with("/api/users.list") && path.contains("cursor=p2") {
            json!({
                "ok": true,
                "members": [
                    {
                        "id": "UALICE",
                        "team_id": "T1",
                        "deleted": false,
                        "is_bot": false,
                        "is_restricted": false,
                        "is_ultra_restricted": false,
                        "is_admin": true,
                        "real_name": "Alice Admin",
                        "profile": {"display_name": "Alice", "email": "ALICE@Acme.Test"}
                    },
                    {
                        "id": "UCAROL",
                        "team_id": "T1",
                        "deleted": false,
                        "is_bot": false,
                        "is_restricted": false,
                        "is_ultra_restricted": false,
                        "is_admin": false,
                        "real_name": "Carol",
                        "profile": {"display_name": "Carol"}
                    },
                    {
                        "id": "UEXT",
                        "team_id": "TOTHER",
                        "deleted": false,
                        "is_bot": false,
                        "is_restricted": false,
                        "is_ultra_restricted": false,
                        "real_name": "External",
                        "profile": {"display_name": "External", "email": "ext@other.test"}
                    }
                ],
                "response_metadata": {"next_cursor": ""}
            })
        } else {
            return None;
        };
        Some(body)
    };
    let members = list_from_stub(handler, async |connector| connector.list_members().await).await?;
    insta::assert_json_snapshot!(members, @r##"
    [
      {
        "id": "UALICE",
        "name": "Alice",
        "email": "alice@acme.test",
        "is_admin": true
      },
      {
        "id": "UBOB",
        "name": "Bob",
        "email": "bob@acme.test",
        "is_admin": false
      },
      {
        "id": "UCAROL",
        "name": "Carol",
        "is_admin": false
      }
    ]
    "##);
    Ok(())
}

#[tokio::test]
async fn list_channels_paginates_filters_archived_and_skips_user_apis() -> TestResult {
    let handler = |path: &str| {
        let body = if path.starts_with("/api/users.conversations") && !path.contains("cursor=c2") {
            json!({
                "ok": true,
                "channels": [
                    {"id": "C_OPS", "name": "ops", "is_private": true, "is_archived": false},
                    {"id": "C_OLD", "name": "archived-old", "is_private": false, "is_archived": true}
                ],
                "response_metadata": {"next_cursor": "c2"}
            })
        } else if path.starts_with("/api/users.conversations") && path.contains("cursor=c2") {
            json!({
                "ok": true,
                "channels": [
                    {"id": "C_GEN", "name": "general", "is_private": false, "is_archived": false}
                ],
                "response_metadata": {"next_cursor": ""}
            })
        } else {
            return None;
        };
        Some(body)
    };
    let channels =
        list_from_stub(handler, async |connector| connector.list_channels().await).await?;
    insta::assert_json_snapshot!(channels, @r##"
    [
      {
        "id": "C_GEN",
        "name": "general",
        "address": "#general",
        "is_private": false
      },
      {
        "id": "C_OPS",
        "name": "ops",
        "address": "#ops",
        "is_private": true
      }
    ]
    "##);
    Ok(())
}

#[tokio::test]
async fn confirm_reply_destination_checks_thread_root_and_refuses_deleted_or_tombstoned()
-> TestResult {
    let handler = |path: &str| {
        if path.starts_with("/api/conversations.info") && path.contains("channel=CKNOW") {
            Some(json!({
                "ok": true,
                "channel": {
                    "id": "CKNOW",
                    "name": "knowledge",
                    "is_im": false,
                    "is_member": true,
                    "is_archived": false
                }
            }))
        } else if path.starts_with("/api/conversations.replies")
            && path.contains("ts=1700000000.000100")
        {
            Some(json!({
                "ok": true,
                "messages": [{"ts": "1700000000.000100", "text": "live root"}]
            }))
        } else if path.starts_with("/api/conversations.replies")
            && path.contains("ts=1700000000.000200")
        {
            Some(json!({"ok": false, "error": "thread_not_found"}))
        } else if path.starts_with("/api/conversations.replies")
            && path.contains("ts=1700000000.000300")
        {
            Some(json!({
                "ok": true,
                "messages": [{"ts": "1700000000.000300", "subtype": "tombstone", "text": "This message was deleted."}]
            }))
        } else {
            None
        }
    };
    list_from_stub(handler, async |connector| {
        connector
            .confirm_reply_destination("CKNOW/1700000000.000100", RequestContext::default())
            .await
            .map_err(|err| ConnectorError::new(err.to_string()))?;

        let missing = connector
            .confirm_reply_destination("CKNOW/1700000000.000200", RequestContext::default())
            .await;
        assert!(
            matches!(missing, Err(instrukt_connector::TargetError::NotFound(_))),
            "expected NotFound on deleted Slack thread root, got: {missing:?}"
        );

        let tombstoned = connector
            .confirm_reply_destination("CKNOW/1700000000.000300", RequestContext::default())
            .await;
        assert!(
            matches!(
                tombstoned,
                Err(instrukt_connector::TargetError::NotFound(_))
            ),
            "expected NotFound on tombstoned Slack thread root, got: {tombstoned:?}"
        );
        Ok(())
    })
    .await
}

#[tokio::test]
async fn cancel_scheduled_message_refuses_unconfirmed_ok_false() -> TestResult {
    let handler = |path: &str| {
        if path.starts_with("/api/chat.deleteScheduledMessage") {
            Some(json!({"ok": false}))
        } else {
            None
        }
    };
    list_from_stub(handler, async |connector| {
        match connector
            .cancel_scheduled_message("Q123", Some("CKNOW"))
            .await
        {
            Ok(channel) => Err(ConnectorError::new(format!(
                "expected refusal on ok:false, got cancelled {channel}"
            ))),
            Err(err) => {
                assert!(
                    err.cause.contains("did not confirm cancellation"),
                    "unexpected error: {}",
                    err.cause
                );
                Ok(())
            }
        }
    })
    .await
}

#[tokio::test]
async fn list_members_refuses_when_pagination_exceeds_page_cap() -> TestResult {
    let handler = |path: &str| {
        if path.starts_with("/api/auth.test") {
            Some(json!({"ok": true, "user_id": "UBOT", "team_id": "T1"}))
        } else if path.starts_with("/api/users.list") {
            Some(json!({
                "ok": true,
                "members": [],
                "response_metadata": {"next_cursor": "more"}
            }))
        } else {
            None
        }
    };
    list_from_stub(handler, async |connector| {
        match connector.list_members().await {
            Ok(_) => Err(ConnectorError::new("expected refusal at 25-page bound")),
            Err(err) => {
                assert!(
                    err.cause.contains("25 pages"),
                    "unexpected error: {}",
                    err.cause
                );
                Ok(())
            }
        }
    })
    .await
}

#[tokio::test]
async fn list_channels_refuses_when_pagination_exceeds_page_cap() -> TestResult {
    let handler = |path: &str| {
        if path.starts_with("/api/users.conversations") {
            Some(json!({
                "ok": true,
                "channels": [],
                "response_metadata": {"next_cursor": "more"}
            }))
        } else {
            None
        }
    };
    list_from_stub(handler, async |connector| {
        match connector.list_channels().await {
            Ok(_) => Err(ConnectorError::new("expected refusal at 25-page bound")),
            Err(err) => {
                assert!(
                    err.cause.contains("25 pages"),
                    "unexpected error: {}",
                    err.cause
                );
                Ok(())
            }
        }
    })
    .await
}

#[tokio::test]
async fn list_scheduled_messages_refuses_when_pagination_exceeds_page_cap() -> TestResult {
    let handler = |path: &str| {
        if path.starts_with("/api/chat.scheduledMessages.list") {
            Some(json!({
                "ok": true,
                "scheduled_messages": [],
                "response_metadata": {"next_cursor": "more"}
            }))
        } else {
            None
        }
    };
    list_from_stub(handler, async |connector| {
        match connector.list_scheduled_messages(None).await {
            Ok(_) => Err(ConnectorError::new("expected refusal at 25-page bound")),
            Err(err) => {
                assert!(
                    err.cause.contains("25 pages"),
                    "unexpected error: {}",
                    err.cause
                );
                Ok(())
            }
        }
    })
    .await
}
