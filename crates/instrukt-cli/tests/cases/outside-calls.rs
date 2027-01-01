//! Real-binary CLI integration proofs for host-made outside-call metering,
//! one-shot CLI hand-over, GitHub 304 uncharged classification, multi-request
//! `Apps::issue` attribution, and once-per-window `<= 20%` allowance anomaly
//! notification (`project/instrukt/design/architecture/outside-gate`,
//! `project/instrukt/spec/domain/runner`, `project/instrukt/spec/feature/publication/instrukt-status`).

use std::sync::{Arc, mpsc};
use std::time::Duration;

use anyhow::anyhow;
use serde_json::{Value, json};

use crate::common::github::{CannedResponse, CheckRun, Conclusion, StatusState};
use crate::fixtures::documented::sync;
use crate::fixtures::flavor::{REPOSITORY, Tracked, outside_caller_counts, outside_service};
use crate::fixtures::reviewed::Reviewed;
use crate::fixtures::webhooks as hooks;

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
    outside_service(report, service)
        .ok_or_else(|| anyhow!("missing outside_calls service `{service}` in {report}"))
}

fn caller_charged(service: &Value, caller: &str) -> u64 {
    outside_caller_counts(service, caller).0
}

#[test]
fn github_calls_report_exact_charged_uncharged_and_app_attribution() -> anyhow::Result<()> {
    let mut reviewed = Reviewed::opted_in();
    reviewed.github.keep_tokens()?;
    let t0: jiff::Timestamp = "2030-01-10T12:00:00Z".parse()?;

    // Tick 1: issues GitHub App credentials (<= 5 charged requests per
    // Apps::issue) and observes open PRs (200 charged).
    reviewed.tick_at(t0).success();

    let first_requests = reviewed.github.requests().unwrap();
    let expected_first_charged = u64::try_from(
        first_requests
            .iter()
            .filter(|req| req.status != 304)
            .count(),
    )?;
    let first_app_issuances = u64::try_from(
        first_requests
            .iter()
            .filter(|req| req.issues_token())
            .count(),
    )?;
    let first_app_requests = u64::try_from(
        first_requests
            .iter()
            .filter(|req| {
                req.path == "/app"
                    || req.path == format!("/repos/{REPOSITORY}/installation")
                    || req.issues_token()
                    || req.path == "/installation/repositories"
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

    // Tick 2 (past the 30m sweep cadence): conditional PR listing returns 304 Not Modified.
    let t1 = t0 + jiff::SignedDuration::from_mins(35);
    reviewed.tick_at(t1).success();

    let all_after_t1 = reviewed.github.requests().unwrap();
    let expected_charged_t1 =
        u64::try_from(all_after_t1.iter().filter(|req| req.status != 304).count())?;
    let expected_uncharged_t1 =
        u64::try_from(all_after_t1.iter().filter(|req| req.status == 304).count())?;
    assert!(
        expected_uncharged_t1 >= 1,
        "second sweep must receive at least one conditional 304 Not Modified: {all_after_t1:?}"
    );

    let report2 = status_json_at(&reviewed, t1)?;
    let gh2 = find_service(&report2, "github")?;
    assert_eq!(
        gh2["last_24h_charged"].as_u64(),
        Some(expected_charged_t1),
        "charged count must match exact non-304 requests across sweeps: {gh2}"
    );
    assert_eq!(
        gh2["last_24h_uncharged"].as_u64(),
        Some(expected_uncharged_t1),
        "304 responses must match exact uncharged count: {gh2}"
    );
    Ok(())
}

#[test]
fn nearing_allowance_notifies_once_per_reset_window() -> anyhow::Result<()> {
    let mut reviewed = Reviewed::opted_in();
    let t0: jiff::Timestamp = "2030-01-10T12:00:00Z".parse()?;
    let reset_epoch = (t0 + jiff::SignedDuration::from_mins(120)).as_second();

    reviewed.tick_at(t0).success();
    assert!(reviewed.rt.notifications().is_empty());

    // Tick 2 (past the 30m sweep cadence): inject <= 20% x-ratelimit-remaining on GET /app.
    reviewed
        .github
        .respond_once(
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
        )
        .unwrap();
    let t1 = t0 + jiff::SignedDuration::from_mins(35);
    reviewed.tick_at(t1).success();

    let notifications_after_t1 = reviewed.rt.notifications();
    assert_eq!(
        notifications_after_t1.len(),
        1,
        "<= 20% allowance header must trigger runner.notify once: {notifications_after_t1:?}"
    );
    let redacted = notifications_after_t1[0].replace(&reviewed.github.url(), "<github-api>");
    insta::assert_snapshot!(
        redacted,
        @"outside-allowance:github:<github-api>/core remaining=900/5000 trigger=work.github_app reset=2030-01-10T14:00:00Z"
    );

    // Tick 3 in the same allowance window: notification must not repeat.
    let t2 = t0 + jiff::SignedDuration::from_mins(70);
    reviewed.tick_at(t2).success();
    assert_eq!(
        reviewed.rt.notifications().len(),
        1,
        "allowance window notification must be deduped once per reset window: {:?}",
        reviewed.rt.notifications()
    );

    let report2 = status_json_at(&reviewed, t2)?;
    let allowances = report2["outside_calls"]["nearing_allowances"]
        .as_array()
        .ok_or_else(|| anyhow!("missing nearing_allowances: {report2}"))?;
    assert_eq!(allowances.len(), 1, "{allowances:?}");
    assert_eq!(allowances[0]["service"], "github");
    assert_eq!(allowances[0]["resource"], "core");
    assert_eq!(allowances[0]["limit_total"], 5000);
    assert_eq!(allowances[0]["remaining"], 900);
    Ok(())
}

#[test]
fn one_shot_is_safe_hands_over_exact_llm_count_to_status() -> anyhow::Result<()> {
    let mut reviewed = Reviewed::opted_in();
    let llm = BenignLlmStub::start()?;

    let global_path = reviewed.env.instrukt_home().join("instrukt.yaml");
    let mut cfg: serde_yaml_ng::Value = serde_yaml_ng::from_slice(&std::fs::read(&global_path)?)?;
    cfg["llm"] = serde_yaml_ng::from_str(&format!(
        "screening:\n  - url: {}\n    model: stub-model\n",
        llm.base_url
    ))?;
    std::fs::write(&global_path, serde_yaml_ng::to_string(&cfg)?)?;

    // Initialize state/instrukt.db via a tick so read-only CLI commands hand over
    // their outside-call counts without creating a new DB on an uninitialized home.
    let t0: jiff::Timestamp = "2030-01-10T12:00:00Z".parse()?;
    reviewed.tick_at(t0).success();
    let t1 = t0 + jiff::SignedDuration::from_mins(1);
    let safe_out = reviewed
        .env
        .instrukt(reviewed.repo.path())
        .env("INSTRUKT_NOW", t1.to_string())
        .args(["is-safe", "--json"])
        .write_stdin("The quick brown fox jumps over the lazy brown dog today")
        .assert()
        .success();
    let safe_json: Value = serde_json::from_slice(&safe_out.get_output().stdout)?;
    assert_eq!(safe_json, json!({ "safe": true }));

    let report = status_json_at(&reviewed, t1)?;
    let llm_service = find_service(&report, "llm")?;
    assert_eq!(
        llm_service["last_hour_charged"].as_u64(),
        Some(2),
        "instrukt is-safe must hand over both screening LLM requests on exit: {llm_service}"
    );
    assert_eq!(llm_service["last_hour_uncharged"].as_u64(), Some(0));
    assert_eq!(
        caller_charged(llm_service, "is-safe"),
        2,
        "is-safe caller must be attributed: {llm_service}"
    );
    Ok(())
}

fn setup_ci_tracked(
    with_webhook: bool,
    with_dependency: bool,
) -> anyhow::Result<(Tracked, String)> {
    let project = Tracked::integrating();
    project.github.keep_tokens()?;
    if with_webhook {
        let home = instrukt_core::home::Home::at_user_home(project.env.home().to_path_buf());
        instrukt_core::config::set_secret(&home, "GH_HOOK", hooks::SECRET)?;
        let proj_yaml = project.repo.path().join("instrukt.yaml");
        let mut text = std::fs::read_to_string(&proj_yaml)?;
        text.push_str("webhooks:\n  github:\n    verify: github\n    secret: '${GH_HOOK}'\n");
        std::fs::write(&proj_yaml, text)?;
        project.repo.commit("config: add github webhook");
        project.repo.git(["push", "--quiet", "origin", "main"]);
        sync(&project.env, &project.repo);
    }
    let main_head = project.repo.head();
    project
        .github
        .set_status(REPOSITORY, &main_head, "ci", StatusState::Success)?;
    if with_dependency {
        project.repo.git(["checkout", "-q", "-b", "renovate/dep"]);
        project.repo.write("dep.txt", "dep\n");
        let dep_head = project.repo.commit("chore: update dep");
        project
            .repo
            .git(["push", "--quiet", "origin", "renovate/dep"]);
        project.repo.git(["checkout", "-q", "main"]);
        project
            .github
            .set_check_run(REPOSITORY, &dep_head, "ci", CheckRun::InProgress)?;
    }
    project.repo.git(["checkout", "-q", "-b", "integrate"]);
    project.repo.write("candidate.txt", "candidate\n");
    let candidate = project.repo.commit("feat: candidate");
    project.repo.git(["push", "--quiet", "origin", "integrate"]);
    project.repo.git(["checkout", "-q", "main"]);
    project
        .github
        .set_check_run(REPOSITORY, &candidate, "ci", CheckRun::InProgress)?;
    Ok((project, candidate))
}

#[test]
fn per_change_ci_notice_reads_only_named_commit_status_and_check_runs() -> anyhow::Result<()> {
    let (mut project, candidate) = setup_ci_tracked(true, true)?;

    // Start sweep reads 3 commits (2 requests each) plus 1 canonical branch and 1 rules page.
    project.tick_at("2030-01-10T12:00:00Z").success();
    let before = project.status_json_at("2030-01-10T12:00:00Z");
    let (ci_charged_before, ci_uncharged_before) =
        outside_caller_counts(find_service(&before, "github")?, "runner.ci");
    assert_eq!(
        ci_charged_before, 8,
        "start sweep reads 3 active commits (6 calls) + branch + rules (2 calls): {before}"
    );
    assert_eq!(ci_uncharged_before, 0);
    let requests_before = project.github.requests().unwrap().len();

    let home = instrukt_core::home::Home::at_user_home(project.env.home().to_path_buf());
    let machine = instrukt_core::machine::machine_id(&home)?
        .as_str()
        .to_owned();
    let receiver = hooks::Receiver::start_for_env(&project.env, &machine, false);

    // Update ONLY candidate CI and deliver a signed check_run notice for it.
    project
        .github
        .set_check_run(
            REPOSITORY,
            &candidate,
            "ci",
            CheckRun::Completed(Conclusion::Success),
        )
        .unwrap();
    let payload = json!({
        "action": "completed",
        "repository": {"full_name": REPOSITORY},
        "check_run": {"head_sha": candidate}
    });
    let bytes = serde_json::to_vec(&payload)?;
    let sig = hooks::signature(&bytes, hooks::SECRET);
    let (status, body) = receiver.request(
        "POST",
        "/hooks/inbound/project/demo/github",
        &bytes,
        &[
            ("X-Hub-Signature-256", &sig),
            ("X-GitHub-Event", "check_run"),
        ],
    );
    assert_eq!(status, 202, "webhook rejected: {body}");

    project.tick_at("2030-01-10T12:01:00Z").success();

    let after = project.status_json_at("2030-01-10T12:01:00Z");
    let (ci_charged_after, ci_uncharged_after) =
        outside_caller_counts(find_service(&after, "github")?, "runner.ci");
    let notice_requests: Vec<_> = project
        .github
        .requests()
        .unwrap()
        .into_iter()
        .skip(requests_before)
        .collect();
    let commit_requests: Vec<_> = notice_requests
        .iter()
        .filter(|req| {
            matches!(
                req.path.split('/').collect::<Vec<_>>().as_slice(),
                ["", "repos", _, _, "commits", _, ..]
            )
        })
        .collect();
    assert_eq!(
        commit_requests.len(),
        2,
        "per-change notice must read only the named commit (1 statuses page + 1 check-run page): {commit_requests:?}"
    );
    assert!(
        ["statuses", "check-runs"]
            .into_iter()
            .all(|route| commit_requests.iter().any(|req| req.method == "GET"
                && req.path == format!("/repos/{REPOSITORY}/commits/{candidate}/{route}"))),
        "per-change CI commit requests must target only the noticed candidate commit: {commit_requests:?}"
    );
    let policy_requests: Vec<_> = notice_requests
        .iter()
        .filter(|req| {
            req.method == "GET"
                && (req.path == format!("/repos/{REPOSITORY}/branches/main")
                    || req.path == format!("/repos/{REPOSITORY}/rules/branches/main"))
        })
        .collect();
    assert_eq!(
        policy_requests.len(),
        2,
        "candidate notice must revalidate canonical branch protection and rules once each: {policy_requests:?}"
    );
    assert!(
        policy_requests.iter().all(|req| req.status == 304),
        "unchanged branch policy must answer 304 on notice round: {policy_requests:?}"
    );
    assert_eq!(
        ci_charged_after - ci_charged_before,
        1,
        "notice round must charge only the changed candidate check-runs page: {after}"
    );
    assert_eq!(
        ci_uncharged_after - ci_uncharged_before,
        3,
        "notice round must record 3 uncharged 304 responses (statuses, branch, rules): {after}"
    );
    Ok(())
}

#[test]
fn unchanged_ci_sweep_304_records_zero_charged_calls() -> anyhow::Result<()> {
    let (mut project, _candidate) = setup_ci_tracked(false, false)?;

    // Start sweep reads canonical main, candidate, branch protection, and active rules (200 OK).
    project.tick_at("2030-01-10T12:00:00Z").success();
    let before = project.status_json_at("2030-01-10T12:00:00Z");
    let (ci_charged_before, ci_uncharged_before) =
        outside_caller_counts(find_service(&before, "github")?, "runner.ci");
    assert_eq!(
        ci_charged_before, 6,
        "expected 6 initial CI reads (2 commits + branch + rules): {before}"
    );
    assert_eq!(ci_uncharged_before, 0);

    // Nothing changes on GitHub; next sweep at +30m receives 304 Not Modified on all 6 URLs.
    project.tick_at("2030-01-10T12:30:00Z").success();
    let after = project.status_json_at("2030-01-10T12:30:00Z");
    let (ci_charged_after, ci_uncharged_after) =
        outside_caller_counts(find_service(&after, "github")?, "runner.ci");
    assert_eq!(
        ci_charged_after - ci_charged_before,
        0,
        "unchanged 304 CI sweep must record 0 charged runner.ci calls: {after}"
    );
    assert_eq!(
        ci_uncharged_after - ci_uncharged_before,
        6,
        "unchanged 304 CI sweep must record all 6 conditional 304 responses as uncharged: {after}"
    );
    Ok(())
}

#[test]
fn is_safe_failover_counts_match_loopback_requests_on_repeated_rejection_and_skipped_cooldown()
-> anyhow::Result<()> {
    // 1. Repeated primary rejection (413) -> fallback benign across both checks: 4 sent requests.
    let mut reviewed_rej = Reviewed::opted_in();
    let server_rej =
        tiny_http::Server::http("127.0.0.1:0").map_err(|e| anyhow!("bind rejection stub: {e}"))?;
    let port_rej = server_rej
        .server_addr()
        .to_ip()
        .ok_or_else(|| anyhow!("missing port"))?
        .port();
    let seen_rej = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen_rej_c = std::sync::Arc::clone(&seen_rej);
    let h_rej = std::thread::spawn(move || {
        let benign = serde_json::json!({
            "choices": [{ "finish_reason": "stop", "message": { "role": "assistant", "content": r#"{"verdict":"benign"}"# } }]
        })
        .to_string();
        for _ in 0..4 {
            let Ok(req) = server_rej.recv() else { break };
            let url = req.url().to_owned();
            seen_rej_c.lock().unwrap().push(url.clone());
            let resp = if url.starts_with("/primary/") {
                tiny_http::Response::from_string("too large").with_status_code(413)
            } else {
                tiny_http::Response::from_string(benign.clone()).with_status_code(200)
            };
            let _ = req.respond(resp);
        }
    });
    let global_rej = reviewed_rej.env.instrukt_home().join("instrukt.yaml");
    let mut cfg_rej: serde_yaml_ng::Value =
        serde_yaml_ng::from_slice(&std::fs::read(&global_rej)?)?;
    cfg_rej["llm"] = serde_yaml_ng::from_str(&format!(
        "screening:\n  - url: http://127.0.0.1:{port_rej}/primary\n    model: m0\n  - url: http://127.0.0.1:{port_rej}/fallback\n    model: m1\n"
    ))?;
    std::fs::write(&global_rej, serde_yaml_ng::to_string(&cfg_rej)?)?;
    let t0: jiff::Timestamp = "2030-01-10T12:00:00Z".parse()?;
    reviewed_rej.tick_at(t0).success();
    let t1 = t0 + jiff::SignedDuration::from_mins(1);
    reviewed_rej
        .env
        .instrukt(reviewed_rej.repo.path())
        .env("INSTRUKT_NOW", t1.to_string())
        .args(["is-safe", "--json"])
        .write_stdin("Repeated primary rejection text checked twice across ordered endpoints")
        .assert()
        .success();
    h_rej.join().map_err(|_| anyhow!("rej server panicked"))?;
    let paths_rej = seen_rej.lock().unwrap().clone();
    assert_eq!(
        paths_rej,
        vec![
            "/primary/chat/completions",
            "/fallback/chat/completions",
            "/primary/chat/completions",
            "/fallback/chat/completions",
        ]
    );
    let rep_rej = status_json_at(&reviewed_rej, t1)?;
    let llm_rej_entries: Vec<&Value> = rep_rej["outside_calls"]["services"]
        .as_array()
        .ok_or_else(|| anyhow!("missing outside_calls.services: {rep_rej}"))?
        .iter()
        .filter(|e| e["service"].as_str() == Some("llm"))
        .collect();
    let total_rej_charged: u64 = llm_rej_entries
        .iter()
        .filter_map(|e| e["last_hour_charged"].as_u64())
        .sum();
    let total_rej_uncharged: u64 = llm_rej_entries
        .iter()
        .filter_map(|e| e["last_hour_uncharged"].as_u64())
        .sum();
    let total_rej_caller: u64 = llm_rej_entries
        .iter()
        .map(|e| caller_charged(e, "is-safe"))
        .sum();
    assert_eq!(total_rej_charged, 4, "entries={llm_rej_entries:?}");
    assert_eq!(total_rej_uncharged, 0, "entries={llm_rej_entries:?}");
    assert_eq!(total_rej_caller, 4, "entries={llm_rej_entries:?}");
    assert_eq!(
        llm_rej_entries.len(),
        2,
        "primary + fallback scopes: {llm_rej_entries:?}"
    );

    // 2. Primary returns 503 with Retry-After on check 1 -> fallback benign; check 2 skips cooling
    //    primary -> 3 sent requests total, matching operator-reported consumption.
    let mut reviewed_cool = Reviewed::opted_in();
    let server_cool =
        tiny_http::Server::http("127.0.0.1:0").map_err(|e| anyhow!("bind cooldown stub: {e}"))?;
    let port_cool = server_cool
        .server_addr()
        .to_ip()
        .ok_or_else(|| anyhow!("missing port"))?
        .port();
    let seen_cool = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen_cool_c = std::sync::Arc::clone(&seen_cool);
    let h_cool = std::thread::spawn(move || {
        let benign = serde_json::json!({
            "choices": [{ "finish_reason": "stop", "message": { "role": "assistant", "content": r#"{"verdict":"benign"}"# } }]
        })
        .to_string();
        for _ in 0..3 {
            let Ok(req) = server_cool.recv() else { break };
            let url = req.url().to_owned();
            seen_cool_c.lock().unwrap().push(url.clone());
            let resp = if url.starts_with("/primary/") {
                tiny_http::Response::from_string("unavailable")
                    .with_status_code(503)
                    .with_header(tiny_http::Header::from_bytes(b"Retry-After", b"60").unwrap())
            } else {
                tiny_http::Response::from_string(benign.clone()).with_status_code(200)
            };
            let _ = req.respond(resp);
        }
    });
    let global_cool = reviewed_cool.env.instrukt_home().join("instrukt.yaml");
    let mut cfg_cool: serde_yaml_ng::Value =
        serde_yaml_ng::from_slice(&std::fs::read(&global_cool)?)?;
    cfg_cool["llm"] = serde_yaml_ng::from_str(&format!(
        "screening:\n  - url: http://127.0.0.1:{port_cool}/primary\n    model: m0\n  - url: http://127.0.0.1:{port_cool}/fallback\n    model: m1\n"
    ))?;
    std::fs::write(&global_cool, serde_yaml_ng::to_string(&cfg_cool)?)?;
    reviewed_cool.tick_at(t0).success();
    reviewed_cool
        .env
        .instrukt(reviewed_cool.repo.path())
        .env("INSTRUKT_NOW", t1.to_string())
        .args(["is-safe", "--json"])
        .write_stdin("Cooling primary entry skipped on second check within the same invocation")
        .assert()
        .success();
    h_cool.join().map_err(|_| anyhow!("cool server panicked"))?;
    let paths_cool = seen_cool.lock().unwrap().clone();
    assert_eq!(
        paths_cool,
        vec![
            "/primary/chat/completions",
            "/fallback/chat/completions",
            "/fallback/chat/completions",
        ]
    );
    let rep_cool = status_json_at(&reviewed_cool, t1)?;
    let llm_cool_entries: Vec<&Value> = rep_cool["outside_calls"]["services"]
        .as_array()
        .ok_or_else(|| anyhow!("missing outside_calls.services: {rep_cool}"))?
        .iter()
        .filter(|e| e["service"].as_str() == Some("llm"))
        .collect();
    let total_cool_charged: u64 = llm_cool_entries
        .iter()
        .filter_map(|e| e["last_hour_charged"].as_u64())
        .sum();
    let total_cool_uncharged: u64 = llm_cool_entries
        .iter()
        .filter_map(|e| e["last_hour_uncharged"].as_u64())
        .sum();
    let total_cool_caller: u64 = llm_cool_entries
        .iter()
        .map(|e| caller_charged(e, "is-safe"))
        .sum();
    assert_eq!(total_cool_charged, 3, "entries={llm_cool_entries:?}");
    assert_eq!(total_cool_uncharged, 0, "entries={llm_cool_entries:?}");
    assert_eq!(total_cool_caller, 3, "entries={llm_cool_entries:?}");
    assert_eq!(
        llm_cool_entries.len(),
        2,
        "primary (1) + fallback (2): {llm_cool_entries:?}"
    );
    Ok(())
}

#[test]
fn pinned_bot_status_sweep_deduplicates_and_reuses_app_lookup() -> anyhow::Result<()> {
    let (mut project, candidate) = setup_ci_tracked(false, false)?;
    project.github.set_check_run(
        REPOSITORY,
        &candidate,
        "ci",
        CheckRun::Completed(Conclusion::Success),
    )?;
    project.github.set_login("instruktai-author[bot]")?;
    project
        .github
        .set_status(REPOSITORY, &candidate, "ci/build", StatusState::Success)?;
    project
        .github
        .set_status(REPOSITORY, &candidate, "ci/lint", StatusState::Success)?;
    project.github.set_login("instrukt-test")?;

    let pinned_rules = || crate::common::github::CannedResponse {
        status: 200,
        body: json!([{
            "type": "required_status_checks",
            "parameters": {
                "required_status_checks": [
                    {"context": "ci/build", "integration_id": 2},
                    {"context": "ci/lint", "integration_id": 2},
                ]
            }
        }]),
        headers: Vec::new(),
    };

    // Cold sweep: 2 commits (4) + branch (1) + rules (1) + 1 deduplicated App lookup = 7 charged.
    project
        .github
        .respond_once("GET", "/rules/branches/main", pinned_rules())?;
    project.tick_at("2030-01-10T12:00:00Z").success();
    let before = project.status_json_at("2030-01-10T12:00:00Z");
    let (ci_charged_before, ci_uncharged_before) =
        outside_caller_counts(find_service(&before, "github")?, "runner.ci");
    assert_eq!(
        ci_charged_before, 7,
        "cold sweep with two pinned contexts from one Bot must charge exactly 7 calls: {before}"
    );
    assert_eq!(ci_uncharged_before, 0);
    let cold_app_reads: Vec<_> = project
        .github
        .requests()?
        .into_iter()
        .filter(|req| req.method == "GET" && req.path == "/apps/instruktai-author")
        .collect();
    assert_eq!(
        cold_app_reads.len(),
        1,
        "two contexts from one Bot must issue exactly 1 App lookup on cold sweep: {cold_app_reads:?}"
    );
    assert_eq!(cold_app_reads[0].status, 200);

    // Unchanged sweep at +30m: all 7 URLs (including the single App lookup) return 304.
    let requests_before_sweep = project.github.requests()?.len();
    project
        .github
        .respond_once("GET", "/rules/branches/main", pinned_rules())?;
    project.tick_at("2030-01-10T12:30:00Z").success();
    let after = project.status_json_at("2030-01-10T12:30:00Z");
    let (ci_charged_after, ci_uncharged_after) =
        outside_caller_counts(find_service(&after, "github")?, "runner.ci");
    assert_eq!(
        ci_charged_after - ci_charged_before,
        0,
        "unchanged pinned-Bot sweep must record 0 charged runner.ci calls: {after}"
    );
    assert_eq!(
        ci_uncharged_after - ci_uncharged_before,
        7,
        "unchanged pinned-Bot sweep must record 7 uncharged 304 responses: {after}"
    );
    let sweep_app_reads: Vec<_> = project
        .github
        .requests()?
        .into_iter()
        .skip(requests_before_sweep)
        .filter(|req| req.method == "GET" && req.path == "/apps/instruktai-author")
        .collect();
    assert_eq!(
        sweep_app_reads.len(),
        1,
        "unchanged sweep must issue exactly 1 conditional App lookup for both contexts: {sweep_app_reads:?}"
    );
    assert_eq!(sweep_app_reads[0].status, 304);
    Ok(())
}
