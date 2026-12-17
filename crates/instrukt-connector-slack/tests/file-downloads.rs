//! Loopback HTTP integration tests for Slack private-file downloads through the
//! public [`SlackKind`] / [`Connector::fetch_attachment`] boundary.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use instrukt_connector::{
    Attachment, AttachmentFetchError, ConnectorError, Declared, Kind, RequestContext,
    SecretResolver,
};
use instrukt_connector_slack::{SlackEndpoint, SlackKind};
use instrukt_outside::{Gate, Report};
use jiff::Timestamp;
use serde_json::json;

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

struct StubServer {
    base: String,
    hits: Arc<AtomicUsize>,
    server: Arc<tiny_http::Server>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Drop for StubServer {
    fn drop(&mut self) {
        self.server.unblock();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn spawn_file_server() -> Result<StubServer, Box<dyn std::error::Error>> {
    let server = Arc::new(
        tiny_http::Server::http("127.0.0.1:0")
            .map_err(|err| std::io::Error::other(err.to_string()))?,
    );
    let base = format!("http://{}", server.server_addr());
    let hits = Arc::new(AtomicUsize::new(0));
    let server_bg = Arc::clone(&server);
    let hits_bg = Arc::clone(&hits);
    let base_bg = base.clone();
    let handle = std::thread::spawn(move || {
        for request in server_bg.incoming_requests() {
            hits_bg.fetch_add(1, Ordering::SeqCst);
            let url = request.url().to_owned();
            let auth_ok = request
                .headers()
                .iter()
                .any(|h| h.field.equiv("Authorization") && h.value.as_str() == "Bearer xoxb-test");
            if !auth_ok {
                let _ = request.respond(tiny_http::Response::empty(401));
                continue;
            }
            if url == "/redirect" {
                if let Ok(loc) =
                    tiny_http::Header::from_bytes("Location", "https://evil.example/steal")
                {
                    let _ = request.respond(tiny_http::Response::empty(302).with_header(loc));
                }
            } else if url == "/html" {
                if let Ok(ct) =
                    tiny_http::Header::from_bytes("Content-Type", "text/html; charset=utf-8")
                {
                    let _ = request.respond(
                        tiny_http::Response::from_string("<html>login</html>").with_header(ct),
                    );
                }
            } else if url == "/too-big" {
                if let Ok(ct) = tiny_http::Header::from_bytes("Content-Type", "audio/mp4") {
                    let _ = request
                        .respond(tiny_http::Response::from_data(vec![7u8; 64]).with_header(ct));
                }
            } else if url == "/ok" {
                if let Ok(ct) = tiny_http::Header::from_bytes("Content-Type", "audio/mp4") {
                    let _ = request.respond(
                        tiny_http::Response::from_data(b"audio-bytes".to_vec()).with_header(ct),
                    );
                }
            } else if url.starts_with("/files.info") && url.contains("file=FFALLBACK") {
                if let Ok(ct) = tiny_http::Header::from_bytes("Content-Type", "application/json") {
                    let body = json!({
                        "ok": true,
                        "file": {
                            "id": "FFALLBACK",
                            "size": 11,
                            "url_private_download": format!("{base_bg}/ok")
                        }
                    })
                    .to_string();
                    let _ = request.respond(tiny_http::Response::from_string(body).with_header(ct));
                }
            } else if url.starts_with("/files.info") && url.contains("file=FMISSING") {
                if let Ok(ct) = tiny_http::Header::from_bytes("Content-Type", "application/json") {
                    let _ = request.respond(
                        tiny_http::Response::from_string(
                            json!({"ok": false, "error": "missing_scope"}).to_string(),
                        )
                        .with_header(ct),
                    );
                }
            } else if url == "/busy" {
                let _ = request.respond(tiny_http::Response::empty(503));
            } else {
                let _ = request.respond(tiny_http::Response::empty(404));
            }
        }
    });
    Ok(StubServer {
        base,
        hits,
        server,
        handle: Some(handle),
    })
}

#[tokio::test]
async fn fetch_attachment_enforces_host_redirect_html_size_and_files_info_fallback()
-> Result<(), Box<dyn std::error::Error>> {
    let stub = spawn_file_server()?;
    let now: Timestamp = "2026-11-20T10:00:00Z".parse()?;
    let mono = Instant::now();
    let gate = Gate::new(
        Arc::new(move || now),
        Arc::new(move || mono),
        Report::to(|_| {}),
    );
    let base = stub.base.clone();
    let endpoint = SlackEndpoint::from_lookup(&|_| Some(base.clone()), gate)?;
    let kind = SlackKind::new(endpoint);
    let mut declared = Declared::default();
    declared.insert_text("app_token", "${APP}");
    declared.insert_text("bot_token", "${BOT}");
    let connector = kind.open("acme", "slack", &declared, &StaticSecrets)?;

    // Upfront size cap makes zero HTTP requests.
    let oversized = Attachment {
        id: "FBIG".into(),
        name: "big.m4a".into(),
        media_type: "audio/mp4".into(),
        size: Some(100),
        locator: Some(format!("{base}/ok")),
    };
    assert_eq!(
        connector
            .fetch_attachment("D1", "1.0", &oversized, 32, RequestContext::default())
            .await,
        Err(AttachmentFetchError::TooLarge)
    );
    assert_eq!(stub.hits.load(Ordering::SeqCst), 0);

    // Foreign host makes zero HTTP requests.
    let foreign = Attachment {
        id: "FEVIL".into(),
        name: "evil.m4a".into(),
        media_type: "audio/mp4".into(),
        size: Some(10),
        locator: Some("https://evil.example/evil.m4a".into()),
    };
    assert_eq!(
        connector
            .fetch_attachment("D1", "1.0", &foreign, 32, RequestContext::default())
            .await,
        Err(AttachmentFetchError::NotPermitted)
    );
    assert_eq!(stub.hits.load(Ordering::SeqCst), 0);

    // 302 redirect is refused without following.
    let redir = Attachment {
        locator: Some(format!("{base}/redirect")),
        size: None,
        ..foreign.clone()
    };
    assert_eq!(
        connector
            .fetch_attachment("D1", "1.0", &redir, 32, RequestContext::default())
            .await,
        Err(AttachmentFetchError::NotPermitted)
    );

    // 200 text/html is refused as NotPermitted.
    let html = Attachment {
        locator: Some(format!("{base}/html")),
        ..redir.clone()
    };
    assert_eq!(
        connector
            .fetch_attachment("D1", "1.0", &html, 32, RequestContext::default())
            .await,
        Err(AttachmentFetchError::NotPermitted)
    );

    // Streaming body over max_bytes is refused as TooLarge.
    let big_body = Attachment {
        locator: Some(format!("{base}/too-big")),
        ..redir.clone()
    };
    assert_eq!(
        connector
            .fetch_attachment("D1", "1.0", &big_body, 32, RequestContext::default())
            .await,
        Err(AttachmentFetchError::TooLarge)
    );

    // Valid download returns exact bytes and content type.
    let ok = Attachment {
        locator: Some(format!("{base}/ok")),
        ..redir.clone()
    };
    let fetched = connector
        .fetch_attachment("D1", "1.0", &ok, 32, RequestContext::default())
        .await?;
    assert_eq!(fetched.bytes, b"audio-bytes");
    assert_eq!(fetched.media_type.as_deref(), Some("audio/mp4"));

    // Missing locator falls back to `files.info`.
    let fallback = Attachment {
        id: "FFALLBACK".into(),
        name: "clip.m4a".into(),
        media_type: "audio/mp4".into(),
        size: None,
        locator: None,
    };
    let fetched = connector
        .fetch_attachment("D1", "1.0", &fallback, 32, RequestContext::default())
        .await?;
    assert_eq!(fetched.bytes, b"audio-bytes");

    // `files.info` missing_scope maps to NotPermitted.
    let missing_scope = Attachment {
        id: "FMISSING".into(),
        ..fallback.clone()
    };
    assert_eq!(
        connector
            .fetch_attachment("D1", "1.0", &missing_scope, 32, RequestContext::default())
            .await,
        Err(AttachmentFetchError::NotPermitted)
    );

    // 503 maps to Unavailable with Gate wait.
    let busy = Attachment {
        locator: Some(format!("{base}/busy")),
        ..redir
    };
    assert!(matches!(
        connector
            .fetch_attachment("D1", "1.0", &busy, 32, RequestContext::default())
            .await,
        Err(AttachmentFetchError::Unavailable(err)) if err.wait.is_some()
    ));

    Ok(())
}
