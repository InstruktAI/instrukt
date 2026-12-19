//! Loopback socket integration tests for `instrukt_runner::github::octocrab_error_reached_wire`.

use std::error::Error;

use instrukt_outside::http::{ClientConfig, build_client};
use instrukt_runner::github::octocrab_error_reached_wire;
use tokio::io::AsyncReadExt as _;
use tokio::net::TcpListener;

type TestResult = Result<(), Box<dyn Error>>;

#[tokio::test]
async fn octocrab_connect_refusal_did_not_reach_wire() -> TestResult {
    let probe = TcpListener::bind("127.0.0.1:0").await?;
    let closed_port = probe.local_addr()?.port();
    drop(probe);

    let client = build_client(&ClientConfig::default())?;
    let crab = octocrab::Octocrab::builder()
        .base_uri(format!("http://127.0.0.1:{closed_port}"))?
        .build_with_reqwest(client)?;
    let Err(err) = crab._get("/repos/o/r").await else {
        return Err("expected octocrab connect refusal error".into());
    };
    assert!(!octocrab_error_reached_wire(&err));
    Ok(())
}

#[tokio::test]
async fn octocrab_post_send_eof_reached_wire() -> TestResult {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let server = tokio::spawn(async move {
        if let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = [0u8; 512];
            let _ = stream.read(&mut buf).await;
            drop(stream);
        }
    });

    let client = build_client(&ClientConfig::default())?;
    let crab = octocrab::Octocrab::builder()
        .base_uri(format!("http://{addr}"))?
        .build_with_reqwest(client)?;
    let Err(err) = crab._get("/repos/o/r").await else {
        return Err("expected octocrab post-send EOF error".into());
    };
    server.await?;
    assert!(octocrab_error_reached_wire(&err));
    Ok(())
}
