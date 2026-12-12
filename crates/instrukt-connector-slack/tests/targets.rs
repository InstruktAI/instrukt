//! Loopback HTTP tests for Slack member listing, channel listing, and target
//! resolution (`TargetKind::Direct { recipient }` vs `TargetKind::Channel` for
//! `Connector::direct_message` vs `Connector::answer`).

use std::error::Error;
use std::sync::Arc;
use std::time::Instant;

use instrukt_connector::{
    Connector, ConnectorError, Declared, Kind, ReachableChannel, ReachableMember, SecretResolver,
    TargetKind, TargetSpec,
};
use instrukt_connector_slack::{API_URL_SETTING, SlackEndpoint, SlackKind};
use instrukt_outside::{CallMeter, Gate, Report};
use jiff::Timestamp;
use serde_json::json;
use tiny_http::{Header, Response, Server};

type TestResult = Result<(), Box<dyn Error>>;

struct StaticSecrets;

impl SecretResolver for StaticSecrets {
    fn resolve(&self, reference: &str) -> Result<String, ConnectorError> {
        match reference {
            "${APP}" => Ok("xapp-test".into()),
            "${BOT}" => Ok("xoxb-test".into()),
            _ => Err(ConnectorError::new("unknown secret")),
        }
    }
}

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
        .resolve_target(&TargetSpec::parse("alice@acme.test")?)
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
        .resolve_target(&TargetSpec::parse("D123")?)
        .await?;
    assert_eq!(by_dm.conversation, "D123");
    assert_eq!(
        by_dm.kind,
        TargetKind::Direct {
            recipient: "UALICE".into()
        }
    );

    let by_threaded_dm = connector
        .resolve_target(&TargetSpec::parse("D123/1700000000.000100")?)
        .await?;
    assert_eq!(by_threaded_dm.conversation, "D123/1700000000.000100");
    assert_eq!(
        by_threaded_dm.kind,
        TargetKind::Direct {
            recipient: "UALICE".into()
        }
    );

    let by_channel_name = connector
        .resolve_target(&TargetSpec::parse("#knowledge")?)
        .await?;
    assert_eq!(by_channel_name.conversation, "CKNOW");
    assert_eq!(by_channel_name.kind, TargetKind::Channel);

    let by_channel_id = connector
        .resolve_target(&TargetSpec::parse("CKNOW")?)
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
    assert_eq!(
        members,
        vec![
            ReachableMember {
                id: "UALICE".into(),
                name: "Alice".into(),
                email: Some("alice@acme.test".into()),
                is_admin: true,
            },
            ReachableMember {
                id: "UBOB".into(),
                name: "Bob".into(),
                email: Some("bob@acme.test".into()),
                is_admin: false,
            },
            ReachableMember {
                id: "UCAROL".into(),
                name: "Carol".into(),
                email: None,
                is_admin: false,
            },
        ]
    );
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
    assert_eq!(
        channels,
        vec![
            ReachableChannel {
                id: "C_GEN".into(),
                name: "general".into(),
                group: None,
                address: "#general".into(),
                is_private: false,
            },
            ReachableChannel {
                id: "C_OPS".into(),
                name: "ops".into(),
                group: None,
                address: "#ops".into(),
                is_private: true,
            },
        ]
    );
    Ok(())
}
