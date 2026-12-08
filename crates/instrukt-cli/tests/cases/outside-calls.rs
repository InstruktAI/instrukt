//! Real-binary CLI integration proofs for host-made outside-call metering,
//! one-shot CLI hand-over, GitHub 304 uncharged classification, multi-request
//! `Apps::issue` attribution, and once-per-window `<= 20%` allowance anomaly
//! notification (`project/instrukt/design/architecture/outside-gate`,
//! `project/instrukt/spec/domain/runner`, `project/instrukt/spec/feature/publication/instrukt-status`).

use std::sync::{Arc, mpsc};
use std::time::Duration;

use anyhow::anyhow;
use serde_json::{Value, json};

use crate::common::github::CannedResponse;
use crate::fixtures::reviewed::Reviewed;

/// Minimal loopback OpenAI-compatible stub answering benign screening verdicts.
struct BenignLlmStub {
    base_url: String,
    stop_tx: mpsc::Sender<()>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl BenignLlmStub {
    fn start() -> anyhow::Result<Self> {
        let server = Arc::new(
            tiny_http::Server::http("127.0.0.1:0")
                .map_err(|err| anyhow!("bind loopback LLM stub: {err}"))?,
        );
        let port = server
            .server_addr()
            .to_ip()
            .ok_or_else(|| anyhow!("LLM stub missing IP address"))?
            .port();
        let server_thread = Arc::clone(&server);
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let handle = std::thread::spawn(move || {
            loop {
                if stop_rx.try_recv().is_ok() {
                    break;
                }
                match server_thread.recv_timeout(Duration::from_millis(25)) {
                    Ok(Some(mut req)) => {
                        let mut sink = Vec::new();
                        let _ = req.as_reader().read_to_end(&mut sink);
                        let payload = json!({
                            "choices": [{
                                "finish_reason": "stop",
                                "message": {
                                    "content": r#"{"verdict":"benign"}"#
                                }
                            }]
                        })
                        .to_string();
                        let mut resp = tiny_http::Response::from_string(payload);
                        if let Ok(ct) =
                            tiny_http::Header::from_bytes("Content-Type", "application/json")
                        {
                            resp.add_header(ct);
                        }
                        let _ = req.respond(resp);
                    }
                    Ok(None) => continue,
                    Err(_) => break,
                }
            }
        });
        Ok(Self {
            base_url: format!("http://127.0.0.1:{port}/v1"),
            stop_tx,
            handle: Some(handle),
        })
    }
}

impl Drop for BenignLlmStub {
    fn drop(&mut self) {
        let _ = self.stop_tx.send(());
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn status_json_at(reviewed: &Reviewed, at: jiff::Timestamp) -> anyhow::Result<Value> {
    let out = reviewed
        .env
        .instrukt(reviewed.repo.path())
        .env("INSTRUKT_NOW", at.to_string())
        .args(["status", "--json"])
        .assert()
        .success();
    Ok(serde_json::from_slice(&out.get_output().stdout)?)
}

fn find_service<'a>(report: &'a Value, service: &str) -> anyhow::Result<&'a Value> {
    report["outside_calls"]["services"]
        .as_array()
        .ok_or_else(|| anyhow!("missing outside_calls.services array: {report}"))?
        .iter()
        .find(|entry| entry["service"].as_str() == Some(service))
        .ok_or_else(|| anyhow!("missing outside_calls service `{service}` in {report}"))
}

fn caller_charged(service: &Value, caller: &str) -> u64 {
    service["top_callers"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| entry["caller"].as_str() == Some(caller))
        .and_then(|entry| entry["charged"].as_u64())
        .unwrap_or(0)
}

#[test]
fn one_shot_is_safe_and_github_calls_report_exact_charged_uncharged_and_notify_once()
-> anyhow::Result<()> {
    let mut reviewed = Reviewed::opted_in();
    let llm = BenignLlmStub::start()?;

    // Point global llm.screening to the loopback stub while preserving
    // FakeGitHub and FakeRuntime settings.
    let global_path = reviewed.env.instrukt_home().join("instrukt.yaml");
    let mut cfg: serde_yaml_ng::Value = serde_yaml_ng::from_slice(&std::fs::read(&global_path)?)?;
    cfg["llm"] = serde_yaml_ng::from_str(&format!(
        "screening:\n  url: {}\n  model: stub-model\n",
        llm.base_url
    ))?;
    std::fs::write(&global_path, serde_yaml_ng::to_string(&cfg)?)?;

    let t0: jiff::Timestamp = "2030-01-10T12:00:00Z".parse()?;
    let reset_epoch = (t0 + jiff::SignedDuration::from_mins(120)).as_second();

    // Tick 1: issues GitHub App credentials (each Apps::issue sequence is <= 5
    // charged requests: /app, /repos/.../installation,
    // /app/installations/.../access_tokens, /installation/repositories,
    // /graphql) and observes open PRs (200 charged).
    reviewed.tick_at(t0).success();

    let first_requests = reviewed.github.requests();
    let expected_first_charged = u64::try_from(
        first_requests
            .iter()
            .filter(|req| req.status != 304)
            .count(),
    )?;
    let first_app_issuances = u64::try_from(
        first_requests
            .iter()
            .filter(|req| req.path.ends_with("/access_tokens"))
            .count(),
    )?;
    let first_app_requests = u64::try_from(
        first_requests
            .iter()
            .filter(|req| {
                req.path == "/app"
                    || req.path.ends_with("/installation")
                    || req.path.ends_with("/access_tokens")
                    || req.path.starts_with("/installation/repositories")
                    || req.path == "/graphql"
            })
            .count(),
    )?;
    assert!(
        first_app_issuances >= 1 && first_app_requests >= 5,
        "expected Apps::issue multi-request sequence (>= 5), got {first_app_requests} across {first_app_issuances} issuances: {first_requests:?}"
    );
    assert!(
        first_app_requests <= first_app_issuances * 5,
        "each Apps::issue sequence must be <= 5 requests, got {first_app_requests} across {first_app_issuances} issuances"
    );

    let report1 = status_json_at(&reviewed, t0)?;
    let gh1 = find_service(&report1, "github")?;
    assert_eq!(
        gh1["last_hour_charged"].as_u64(),
        Some(expected_first_charged),
        "charged count must equal exact non-304 GitHub HTTP requests: {gh1}"
    );
    assert_eq!(gh1["last_hour_uncharged"].as_u64(), Some(0));
    assert_eq!(
        caller_charged(gh1, "work.github_app"),
        first_app_requests,
        "work.github_app must count every request in Apps::issue including /graphql: {gh1}"
    );
    assert!(
        caller_charged(gh1, "runner.review.observe") >= 1,
        "runner.review.observe must be attributed: {gh1}"
    );
    assert!(
        reviewed.rt.notifications().is_empty(),
        "no allowance warning expected at 4999/5000: {:?}",
        reviewed.rt.notifications()
    );

    // Tick 2 (past the 30m sweep cadence): inject a <= 20%
    // x-ratelimit-remaining header on GET /app (directly exercising raw
    // octocrab metering inside _apps.rs::get_json) while the PR listing
    // returns 304 Not Modified (uncharged under ChargeRule::GitHub).
    reviewed.github.respond_once(
        "GET",
        "/app",
        CannedResponse {
            status: 200,
            headers: vec![
                ("x-ratelimit-limit".into(), "5000".into()),
                ("x-ratelimit-remaining".into(), "900".into()),
                ("x-ratelimit-reset".into(), reset_epoch.to_string()),
                ("x-ratelimit-resource".into(), "core".into()),
            ],
            body: json!({"id": 1, "slug": "instrukt-project"}),
        },
    );
    let t1 = t0 + jiff::SignedDuration::from_mins(35);
    reviewed.tick_at(t1).success();

    let all_after_t1 = reviewed.github.requests();
    let expected_charged_t1 =
        u64::try_from(all_after_t1.iter().filter(|req| req.status != 304).count())?;
    let expected_uncharged_t1 =
        u64::try_from(all_after_t1.iter().filter(|req| req.status == 304).count())?;
    assert!(
        expected_uncharged_t1 >= 1,
        "second tick must receive at least one conditional 304 Not Modified: {all_after_t1:?}"
    );

    let notifications_after_t1 = reviewed.rt.notifications();
    assert_eq!(
        notifications_after_t1.len(),
        1,
        "<= 20% allowance header must trigger runner.notify once: {notifications_after_t1:?}"
    );
    assert!(
        notifications_after_t1[0].contains("github")
            && notifications_after_t1[0].contains("core")
            && notifications_after_t1[0].contains("900/5000"),
        "notification must identify service, resource, and remaining/limit: {:?}",
        notifications_after_t1[0]
    );

    // Tick 3 in the same allowance window (past the next 30m sweep cadence):
    // notification must not repeat.
    let t2 = t0 + jiff::SignedDuration::from_mins(70);
    reviewed.tick_at(t2).success();
    assert_eq!(
        reviewed.rt.notifications().len(),
        1,
        "allowance window notification must be deduped once per reset window: {:?}",
        reviewed.rt.notifications()
    );

    let report2 = status_json_at(&reviewed, t2)?;
    let gh2 = find_service(&report2, "github")?;
    assert!(
        gh2["last_24h_charged"].as_u64().unwrap_or(0) >= expected_charged_t1,
        "charged count should accumulate across ticks: {gh2}"
    );
    assert!(
        gh2["last_24h_uncharged"].as_u64().unwrap_or(0) >= expected_uncharged_t1,
        "304 responses must be tracked in last_24h_uncharged: {gh2}"
    );
    let allowances = report2["outside_calls"]["nearing_allowances"]
        .as_array()
        .ok_or_else(|| anyhow!("missing nearing_allowances: {report2}"))?;
    assert_eq!(allowances.len(), 1, "{allowances:?}");
    assert_eq!(allowances[0]["service"], "github");
    assert_eq!(allowances[0]["resource"], "core");
    assert_eq!(allowances[0]["limit_total"], 5000);
    assert_eq!(allowances[0]["remaining"], 900);

    // One-shot CLI command (`instrukt is-safe --json`): flushes its 2 LLM
    // screening calls on exit into state/instrukt.db.
    let t3 = t2 + jiff::SignedDuration::from_mins(1);
    let safe_out = reviewed
        .env
        .instrukt(reviewed.repo.path())
        .env("INSTRUKT_NOW", t3.to_string())
        .args(["is-safe", "--json"])
        .write_stdin("The quick brown fox jumps over the lazy brown dog today")
        .assert()
        .success();
    let safe_json: Value = serde_json::from_slice(&safe_out.get_output().stdout)?;
    assert_eq!(safe_json, json!({ "safe": true }));

    let report3 = status_json_at(&reviewed, t3)?;
    let llm_service = find_service(&report3, "llm")?;
    assert_eq!(
        llm_service["last_hour_charged"].as_u64(),
        Some(2),
        "instrukt is-safe must hand over both screening LLM requests on exit: {llm_service}"
    );
    assert_eq!(llm_service["last_hour_uncharged"].as_u64(), Some(0));
    assert_eq!(
        caller_charged(llm_service, "cli.is_safe"),
        2,
        "cli.is_safe caller must be attributed: {llm_service}"
    );

    Ok(())
}
