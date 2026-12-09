//! Loopback socket integration tests for `instrukt_outside::http` wire-reach
//! classification (`reqwest_error_reached_wire`, `error_chain_reached_wire`,
//! `octocrab_error_reached_wire`).

use std::error::Error;
use std::time::Duration;

use instrukt_outside::http::{
    ClientConfig, build_client, error_chain_reached_wire, octocrab_error_reached_wire,
    reqwest_error_reached_wire,
};
use tokio::io::AsyncReadExt as _;
use tokio::net::TcpListener;

type TestResult = Result<(), Box<dyn Error>>;

#[tokio::test]
async fn reqwest_connect_refusal_did_not_reach_wire() -> TestResult {
    let probe = TcpListener::bind("127.0.0.1:0").await?;
    let closed_port = probe.local_addr()?.port();
    drop(probe);

    let client = build_client(&ClientConfig::default())?;
    let Err(err) = client
        .get(format!("http://127.0.0.1:{closed_port}/ping"))
        .send()
        .await
    else {
        return Err("expected connect refusal error".into());
    };
    assert!(!reqwest_error_reached_wire(&err));
    assert!(!error_chain_reached_wire(&err));
    Ok(())
}

#[tokio::test]
async fn reqwest_post_send_eof_reached_wire() -> TestResult {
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
    let Err(err) = client.get(format!("http://{addr}/drop")).send().await else {
        return Err("expected post-send EOF error".into());
    };
    server.await?;
    assert!(reqwest_error_reached_wire(&err));
    assert!(error_chain_reached_wire(&err));
    Ok(())
}

#[tokio::test]
async fn reqwest_read_timeout_reached_wire() -> TestResult {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        if let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = [0u8; 512];
            let _ = stream.read(&mut buf).await;
            let _ = done_rx.await;
        }
    });

    let client = build_client(&ClientConfig {
        connect_timeout: Duration::from_secs(2),
        request_timeout: Duration::from_millis(80),
        ..ClientConfig::default()
    })?;
    let Err(err) = client.get(format!("http://{addr}/slow")).send().await else {
        return Err("expected read timeout error".into());
    };
    let _ = done_tx.send(());
    server.await?;
    assert!(reqwest_error_reached_wire(&err));
    assert!(error_chain_reached_wire(&err));
    Ok(())
}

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
