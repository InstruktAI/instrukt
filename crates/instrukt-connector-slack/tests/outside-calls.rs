//! Loopback socket integration tests for Slack Web API and Socket Mode
//! outside-call metering through the public [`SlackKind`] / [`Connector`]
//! boundary.

use std::error::Error;
use std::sync::Arc;
use std::time::Instant;

use futures_util::SinkExt as _;
use instrukt_connector::{
    Connector, ConnectorError, Declared, Inbox, Incoming, Kind, Place, SecretResolver,
};
use instrukt_connector_slack::{API_URL_SETTING, SlackEndpoint, SlackKind};
use instrukt_outside::{CallMeter, Gate, Report};
use jiff::Timestamp;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::Message;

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

struct ShutdownOnConnected {
    shutdown: watch::Sender<bool>,
}

impl Inbox for ShutdownOnConnected {
    fn retain(&self, _incoming: Incoming) -> Result<(), ConnectorError> {
        Ok(())
    }

    fn connected(&self) {
        let _ = self.shutdown.send(true);
    }

    fn unretained(&self, _cause: &str) {}
}

fn open_metered(url: String) -> Result<(Box<dyn Connector>, CallMeter), Box<dyn Error>> {
    let gate = Gate::new(
        Arc::new(Timestamp::now),
        Arc::new(Instant::now),
        Report::log(),
    );
    let meter = CallMeter::new();
    let endpoint = SlackEndpoint::from_lookup_metered(
        &|key| (key == API_URL_SETTING).then(|| url.clone()),
        gate,
        meter.clone(),
        "connector.slack",
    )?;
    let kind = SlackKind::new(endpoint);
    let mut declared = Declared::default();
    declared.insert_text("app_token", "${APP}");
    declared.insert_text("bot_token", "${BOT}");
    let connector = kind.open("acme", "slack", &declared, &StaticSecrets)?;
    Ok((connector, meter))
}

fn charged_total(meter: &CallMeter) -> u64 {
    meter
        .drain()
        .counts
        .iter()
        .filter(|b| b.charged)
        .map(|b| b.count)
        .sum()
}

/// Serves one `apps.connections.open` (pointing at `ws_url`) and one
/// `auth.test` over loopback HTTP so `Connector::listen` reaches `open_socket`.
async fn spawn_socket_mode_api_stub(
    ws_url: String,
) -> Result<(String, tokio::task::JoinHandle<()>), Box<dyn Error>> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let handle = tokio::spawn(async move {
        for _ in 0..2 {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let body = if req.contains("apps.connections.open") {
                serde_json::json!({"ok": true, "url": ws_url}).to_string()
            } else {
                r#"{"ok":true,"user_id":"U1","team_id":"T1"}"#.to_owned()
            };
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(reply.as_bytes()).await;
        }
    });
    Ok((format!("http://{addr}"), handle))
}

#[tokio::test]
async fn slack_connect_refusal_records_zero_calls() -> TestResult {
    let probe = TcpListener::bind("127.0.0.1:0").await?;
    let closed_port = probe.local_addr()?.port();
    drop(probe);

    let (connector, meter) = open_metered(format!("http://127.0.0.1:{closed_port}"))?;
    let place = Place("C1".into(), "1.0".into());
    assert!(
        connector
            .status(
                &place,
                Some("is working on your request"),
                instrukt_connector::RequestContext::default(),
            )
            .await
            .is_err()
    );
    let snapshot = meter.drain();
    assert!(
        snapshot.counts.is_empty(),
        "connect refusal must record 0 calls, got: {:?}",
        snapshot.counts
    );
    Ok(())
}

#[tokio::test]
async fn slack_connect_timeout_records_zero_calls() -> TestResult {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
    // Accept TCP and hold open without replying to TLS ClientHello so the
    // connect phase stalls past `CONNECT_TIMEOUT` before any HTTP bytes leave.
    let server = tokio::spawn(async move {
        if let Ok((_stream, _)) = listener.accept().await {
            let _ = done_rx.await;
        }
    });

    let (connector, meter) = open_metered(format!("https://{addr}"))?;
    let place = Place("C1".into(), "1.0".into());
    assert!(
        connector
            .status(
                &place,
                Some("is working on your request"),
                instrukt_connector::RequestContext::default(),
            )
            .await
            .is_err()
    );
    let _ = done_tx.send(());
    server.await?;
    let snapshot = meter.drain();
    assert!(
        snapshot.counts.is_empty(),
        "connect timeout must record 0 calls, got: {:?}",
        snapshot.counts
    );
    Ok(())
}

#[tokio::test]
async fn slack_post_send_eof_records_one_call() -> TestResult {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let server = tokio::spawn(async move {
        if let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = [0u8; 512];
            let _ = stream.read(&mut buf).await;
            drop(stream);
        }
    });

    let (connector, meter) = open_metered(format!("http://{addr}"))?;
    let place = Place("C1".into(), "1.0".into());
    assert!(
        connector
            .status(
                &place,
                Some("is working on your request"),
                instrukt_connector::RequestContext::default(),
            )
            .await
            .is_err()
    );
    server.await?;
    assert_eq!(
        charged_total(&meter),
        1,
        "post-send EOF must record 1 charged call"
    );
    Ok(())
}

#[tokio::test]
async fn slack_wire_response_records_one_call() -> TestResult {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let server = tokio::spawn(async move {
        if let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf).await;
            let body = r#"{"ok":true}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes()).await;
        }
    });

    let (connector, meter) = open_metered(format!("http://{addr}"))?;
    let place = Place("C1".into(), "1.0".into());
    connector
        .status(
            &place,
            Some("is working on your request"),
            instrukt_connector::RequestContext::default(),
        )
        .await?;
    server.await?;
    assert_eq!(
        charged_total(&meter),
        1,
        "wire response must record 1 charged call"
    );
    Ok(())
}

#[tokio::test]
async fn slack_outer_read_timeout_records_one_call() -> TestResult {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
    // Accept TCP and read the request bytes, then hold the connection open
    // past `STATUS_TIMEOUT` so `Err(Elapsed)` fires after connect.
    let server = tokio::spawn(async move {
        if let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = [0u8; 512];
            let _ = stream.read(&mut buf).await;
            let _ = done_rx.await;
        }
    });

    let (connector, meter) = open_metered(format!("http://{addr}"))?;
    let place = Place("C1".into(), "1.0".into());
    assert!(
        connector
            .status(
                &place,
                Some("is working on your request"),
                instrukt_connector::RequestContext::default(),
            )
            .await
            .is_err()
    );
    let _ = done_tx.send(());
    server.await?;
    assert_eq!(
        charged_total(&meter),
        1,
        "outer read timeout after connect must record 1 charged call"
    );
    Ok(())
}

#[tokio::test]
async fn slack_api_error_response_records_one_call() -> TestResult {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let server = tokio::spawn(async move {
        if let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf).await;
            let body = r#"{"ok":false,"error":"invalid_auth"}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes()).await;
        }
    });

    let (connector, meter) = open_metered(format!("http://{addr}"))?;
    let place = Place("C1".into(), "1.0".into());
    assert!(
        connector
            .status(
                &place,
                Some("is working on your request"),
                instrukt_connector::RequestContext::default(),
            )
            .await
            .is_err()
    );
    server.await?;
    assert_eq!(
        charged_total(&meter),
        1,
        "Slack ok:false API error must record 1 charged call"
    );
    Ok(())
}

#[tokio::test]
async fn socket_mode_connect_refusal_records_zero_connection_opens() -> TestResult {
    let probe = TcpListener::bind("127.0.0.1:0").await?;
    let closed_port = probe.local_addr()?.port();
    drop(probe);

    let (api_url, api_server) =
        spawn_socket_mode_api_stub(format!("ws://127.0.0.1:{closed_port}/link")).await?;
    let (connector, meter) = open_metered(api_url)?;
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let inbox = Arc::new(ShutdownOnConnected {
        shutdown: shutdown_tx,
    });

    let outcome = connector.listen(inbox, shutdown_rx).await;
    api_server.await?;
    assert!(outcome.is_err());
    // Exactly 2 Web API calls (`apps.connections.open` + `auth.test`) and 0
    // Socket Mode connection opens.
    assert_eq!(
        charged_total(&meter),
        2,
        "Socket Mode connect refusal must record 0 connection opens beyond the 2 Web API calls"
    );
    Ok(())
}

#[tokio::test]
async fn socket_mode_http_rejection_records_one_connection_open() -> TestResult {
    let ws_listener = TcpListener::bind("127.0.0.1:0").await?;
    let ws_addr = ws_listener.local_addr()?;
    let ws_server = tokio::spawn(async move {
        if let Ok((mut stream, _)) = ws_listener.accept().await {
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf).await;
            let _ = stream
                .write_all(
                    b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await;
        }
    });

    let (api_url, api_server) = spawn_socket_mode_api_stub(format!("ws://{ws_addr}/link")).await?;
    let (connector, meter) = open_metered(api_url)?;
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let inbox = Arc::new(ShutdownOnConnected {
        shutdown: shutdown_tx,
    });

    let outcome = connector.listen(inbox, shutdown_rx).await;
    api_server.await?;
    ws_server.await?;
    assert!(outcome.is_err());
    // 2 Web API calls (`apps.connections.open` + `auth.test`) + 1 rejected WS upgrade.
    assert_eq!(
        charged_total(&meter),
        3,
        "Socket Mode HTTP upgrade rejection must record 1 connection open"
    );
    Ok(())
}

#[tokio::test]
async fn socket_mode_handshake_and_hello_records_one_connection_open() -> TestResult {
    let ws_listener = TcpListener::bind("127.0.0.1:0").await?;
    let ws_addr = ws_listener.local_addr()?;
    let ws_server = tokio::spawn(async move {
        if let Ok((stream, _)) = ws_listener.accept().await
            && let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await
        {
            let _ = ws.send(Message::Text(r#"{"type":"hello"}"#.into())).await;
        }
    });

    let (api_url, api_server) = spawn_socket_mode_api_stub(format!("ws://{ws_addr}/link")).await?;
    let (connector, meter) = open_metered(api_url)?;
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let inbox = Arc::new(ShutdownOnConnected {
        shutdown: shutdown_tx,
    });

    connector.listen(inbox, shutdown_rx).await?;
    api_server.await?;
    ws_server.await?;
    // 2 Web API calls (`apps.connections.open` + `auth.test`) + 1 WS connection open.
    assert_eq!(
        charged_total(&meter),
        3,
        "Socket Mode successful handshake must record 1 connection open"
    );
    Ok(())
}
