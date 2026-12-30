//! The Socket Mode handshake while macOS cannot list the certificates the
//! computer trusts. The loopback stand-ins of the other tests speak plain
//! `ws`, so only this one reaches the handshake's TLS.
#![cfg(target_os = "macos")]

use std::error::Error;
use std::process::Command;
use std::sync::Arc;
use std::time::Instant;

#[path = "support/secrets.rs"]
mod secrets;

use instrukt_connector::{ConnectorError, Declared, Inbox, Incoming, Kind as _};
use instrukt_connector_slack::{API_URL_SETTING, SlackEndpoint, SlackKind};
use instrukt_outside::{Gate, Report};
use jiff::Timestamp;
use secrets::StaticSecrets;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use tokio::sync::watch;

type TestResult = Result<(), Box<dyn Error>>;

/// The setting a listing of the trusted certificates reads first; macOS's own
/// certificate check does not read it.
const LISTING_SETTING: &str = "SSL_CERT_FILE";
const MISSING: &str = "/nonexistent/instrukt-test-certificates.pem";

/// The first byte of a TLS handshake record.
const TLS_HANDSHAKE: u8 = 0x16;

struct NoInbox;

impl Inbox for NoInbox {
    fn retain(&self, _incoming: Incoming) -> Result<(), ConnectorError> {
        Ok(())
    }
    fn member_joined(&self, _member: &str) -> Result<(), ConnectorError> {
        Ok(())
    }
    fn connected(&self) {}
    fn unretained(&self, _cause: &str) {}
}

#[tokio::test]
async fn the_socket_handshake_starts_while_macos_cannot_list_its_certificates() -> TestResult {
    // The setting belongs to a whole process, so this test runs itself in one
    // that has it.
    if std::env::var(LISTING_SETTING).as_deref() != Ok(MISSING) {
        let status = Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "the_socket_handshake_starts_while_macos_cannot_list_its_certificates",
            ])
            .env(LISTING_SETTING, MISSING)
            .status()?;
        assert!(status.success());
        return Ok(());
    }
    let socket = TcpListener::bind("127.0.0.1:0").await?;
    let socket_url = format!("wss://{}/link", socket.local_addr()?);
    let first_byte = tokio::spawn(async move {
        let (mut stream, _) = socket.accept().await?;
        stream.read_u8().await
    });
    let api = TcpListener::bind("127.0.0.1:0").await?;
    let api_url = format!("http://{}", api.local_addr()?);
    let api = tokio::spawn(async move {
        while let Ok((mut stream, _)) = api.accept().await {
            let mut request = [0u8; 2048];
            let read = stream.read(&mut request).await.unwrap_or(0);
            let body =
                if String::from_utf8_lossy(&request[..read]).contains("apps.connections.open") {
                    serde_json::json!({"ok": true, "url": socket_url}).to_string()
                } else {
                    r#"{"ok":true,"user_id":"U1","team_id":"T1"}"#.to_owned()
                };
            let head = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close";
            let reply = format!("{head}\r\nContent-Length: {}\r\n\r\n{body}", body.len());
            let _ = stream.write_all(reply.as_bytes()).await;
        }
    });

    let gate = Gate::new(
        Arc::new(Timestamp::now),
        Arc::new(Instant::now),
        Report::log(),
    );
    let endpoint = SlackEndpoint::from_lookup(
        &|key| (key == API_URL_SETTING).then(|| api_url.clone()),
        gate,
    )?;
    let mut declared = Declared::default();
    declared.insert_text("app_token", "${APP}");
    declared.insert_text("bot_token", "${BOT}");
    let connector = SlackKind::new(endpoint).open("acme", "slack", &declared, &StaticSecrets)?;
    let (_stop, stopped) = watch::channel(false);
    // The stand-in closes after the first byte, so the connection itself fails.
    assert!(connector.listen(Arc::new(NoInbox), stopped).await.is_err());
    api.abort();
    assert_eq!(first_byte.await??, TLS_HANDSHAKE);
    Ok(())
}
