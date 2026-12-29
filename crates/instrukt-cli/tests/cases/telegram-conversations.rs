//! End-to-end CLI scenarios for the Telegram connector through the real
//! `instrukt` binary (`instrukt run`, `instrukt status --json`, `instrukt config schema`)
//! against a local loopback Telegram Bot API stand-in (`UC-TG1`, `UC-TG3`, `UC-TG5`).

use std::collections::VecDeque;
use std::io::Read as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use instrukt_company::conversations::{ConnectionState, Status};
use instrukt_connector_telegram::API_URL_SETTING;
use instrukt_core::ids::ProjectSlug;
use serde_json::{Value, json};
use tiny_http::{Header, Response, Server, StatusCode};

use crate::common::TestEnv;
use crate::fixtures::conversing::{Company, patch_company, publish_company_procedure, wait};

struct MockResp {
    status: u16,
    body: Vec<u8>,
}

impl MockResp {
    fn json(status: u16, value: Value) -> Self {
        Self {
            status,
            body: serde_json::to_vec(&value).unwrap_or_default(),
        }
    }
}

#[derive(Debug, Clone)]
struct RecordedReq {
    path: String,
    body: String,
}

struct FakeTelegramStandIn {
    base_url: String,
    requests: Arc<Mutex<Vec<RecordedReq>>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl FakeTelegramStandIn {
    fn start(
        handler: Arc<dyn Fn(&RecordedReq) -> MockResp + Send + Sync>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let server = Server::http("127.0.0.1:0")?;
        let addr = server
            .server_addr()
            .to_ip()
            .ok_or("tiny_http server had no IP address")?;
        let base_url = format!("http://{addr}");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let requests_bg = Arc::clone(&requests);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);

        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match server.recv_timeout(Duration::from_millis(20)) {
                    Ok(Some(mut req)) => {
                        let mut body = String::new();
                        let _ = req.as_reader().read_to_string(&mut body);
                        let recorded = RecordedReq {
                            path: req.url().to_owned(),
                            body,
                        };
                        requests_bg
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .push(recorded.clone());
                        let reply = handler(&recorded);
                        let mut resp = Response::from_data(reply.body)
                            .with_status_code(StatusCode(reply.status));
                        if let Ok(hdr) = Header::from_bytes("Content-Type", "application/json") {
                            resp = resp.with_header(hdr);
                        }
                        let _ = req.respond(resp);
                    }
                    Ok(None) => {}
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            base_url,
            requests,
            stop,
            handle: Some(handle),
        })
    }

    fn requests(&self) -> Vec<RecordedReq> {
        self.requests
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl Drop for FakeTelegramStandIn {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

pub(crate) fn telegram_company_home(
    env: &TestEnv,
    name: &str,
    secrets: &[(&str, &str)],
    settings: &str,
) {
    let here = env.path("");
    env.run(&here, ["config", "init", "--company", name])
        .success();
    env.place_company_project(name);
    for (reference, value) in secrets {
        env.instrukt(&here)
            .args(["secrets", "set", reference, "--company", name])
            .write_stdin(*value)
            .assert()
            .success();
    }
    patch_company(env, name, settings);
    let company_dir = env.instrukt_home().join("companies").join(name);
    if !company_dir.join(".git").exists() {
        env.git(&company_dir, ["init", "--quiet", "--initial-branch=main"]);
    }
    env.git(&company_dir, ["add", ".gitignore", "company.yaml"]);
    env.git(
        &company_dir,
        [
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "init telegram company",
        ],
    );
}

fn connector_state(c: &Company, company: &str, connector: &str) -> Option<ConnectionState> {
    let target = ProjectSlug::parse(company).ok()?;
    let status: Status = serde_json::from_value(c.status()["conversations"].clone()).ok()?;
    status
        .connectors
        .into_iter()
        .find(|entry| {
            ProjectSlug::parse(&entry.company).as_ref() == Ok(&target)
                && entry.connector == connector
        })
        .map(|entry| entry.state)
}

fn refused_at_start(c: &Company) -> Result<String, Box<dyn std::error::Error>> {
    struct Started(std::process::Child);
    impl Drop for Started {
        fn drop(&mut self) {
            if self.0.try_wait().ok().flatten().is_none() {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
    }
    let mut run = Started(
        c.env
            .instrukt_process(c.env.home())
            .arg("run")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()?,
    );
    wait("`instrukt run` to refuse remote Telegram address", || {
        run.0.try_wait().ok().flatten().is_some()
    });
    assert!(!run.0.wait()?.success());
    let mut stderr = String::new();
    run.0
        .stderr
        .take()
        .ok_or("missing stderr pipe")?
        .read_to_string(&mut stderr)?;
    Ok(stderr)
}

// spec: project/instrukt/spec/feature/company/telegram-conversations UC-TG1
#[test]
fn telegram_connector_connects_outward_surfaces_refused_tokens_and_redacts_secrets() {
    let good_token = "1001:GOOD_TG_SECRET_ALPHA";
    let bad_token = "1002:BAD_TG_SECRET_BETA";
    let conflict_token = "1003:CONFLICT_TG_SECRET_GAMMA";

    let stand_in = FakeTelegramStandIn::start(Arc::new(move |req| {
        if req.path.contains(bad_token) {
            MockResp::json(
                401,
                json!({"ok": false, "error_code": 401, "description": format!("Unauthorized {bad_token}")}),
            )
        } else if req.path.contains(conflict_token) && req.path.ends_with("/getUpdates") {
            MockResp::json(
                409,
                json!({"ok": false, "error_code": 409, "description": "Conflict: terminated by other getUpdates request"}),
            )
        } else if req.path.ends_with("/getMe") {
            MockResp::json(
                200,
                json!({"ok": true, "result": {"id": 1001, "is_bot": true, "first_name": "AcmeBot", "username": "acme_tg_bot"}}),
            )
        } else {
            MockResp::json(200, json!({"ok": true, "result": []}))
        }
    }))
    .unwrap();

    let mut c = Company::new("");
    telegram_company_home(
        &c.env,
        "tg-good",
        &[("TG_TOKEN", good_token)],
        "{connectors: {telegram: {handle: '@tg-good', bot_token: '${TG_TOKEN}'}}}",
    );
    telegram_company_home(
        &c.env,
        "tg-bad",
        &[("TG_TOKEN", bad_token)],
        "{connectors: {telegram: {handle: '@tg-bad', bot_token: '${TG_TOKEN}'}}}",
    );
    telegram_company_home(
        &c.env,
        "tg-conflict",
        &[("TG_TOKEN", conflict_token)],
        "{connectors: {telegram: {handle: '@tg-conflict', bot_token: '${TG_TOKEN}'}}}",
    );

    // Schema documents `bot_token` and BotFather setup without leaking secrets
    let schema_out = c
        .env
        .run(
            &c.env.path(""),
            [
                "config",
                "schema",
                "--company",
                "tg-good",
                "connectors.telegram",
            ],
        )
        .success();
    let schema_text = String::from_utf8(schema_out.get_output().stdout.clone()).unwrap();
    assert!(schema_text.contains("bot_token"));
    assert!(schema_text.contains("BotFather"));
    assert!(!schema_text.contains(good_token));

    // Remote non-loopback API URL is refused at startup
    c.env
        .set_env(API_URL_SETTING, "https://evil.example.test/api");
    let stderr = refused_at_start(&c).unwrap();
    assert!(
        stderr.contains(API_URL_SETTING),
        "unexpected stderr: {stderr}"
    );

    // Point at local loopback stand-in and start runner
    c.env.set_env(API_URL_SETTING, &stand_in.base_url);
    c.run();

    wait("tg-good telegram connector to connect", || {
        connector_state(&c, "tg-good", "telegram") == Some(ConnectionState::Connected)
    });
    wait("tg-bad 401 connector to surface Failed", || {
        connector_state(&c, "tg-bad", "telegram") == Some(ConnectionState::Failed)
    });
    wait("tg-conflict 409 connector to surface Failed", || {
        connector_state(&c, "tg-conflict", "telegram") == Some(ConnectionState::Failed)
    });

    // Healthy connector remains connected while failed ones are visible, and zero tokens leak in status
    assert_eq!(
        connector_state(&c, "tg-good", "telegram"),
        Some(ConnectionState::Connected)
    );
    let raw_status = serde_json::to_string(&c.status()).unwrap();
    for secret in [good_token, bad_token, conflict_token] {
        assert!(
            !raw_status.contains(secret),
            "bot token leaked in operator status: {raw_status}"
        );
    }
}

// spec: project/instrukt/spec/feature/company/telegram-conversations UC-TG3
#[test]
fn workspace_only_telegram_connectors_refuse_senders_without_fetching_attachments() {
    let token_members = "2001:MEMBERS_ONLY_TOKEN";
    let token_admins = "2002:ADMINS_ONLY_TOKEN";
    let now_sec = jiff::Timestamp::now().as_second();
    let members_queue = Arc::new(Mutex::new(VecDeque::from([json!([{
        "update_id": 10,
        "message": {
            "message_id": 1,
            "date": now_sec,
            "chat": {"id": 44001, "type": "private"},
            "from": {"id": 44001, "is_bot": false, "first_name": "Stranger"},
            "text": "Read my attachment",
            "document": {
                "file_id": "should_never_fetch_members",
                "file_unique_id": "u_mem",
                "file_name": "invoice.pdf",
                "mime_type": "application/pdf",
                "file_size": 512
            }
        }
    }])])));
    let admins_queue = Arc::new(Mutex::new(VecDeque::from([json!([{
        "update_id": 20,
        "message": {
            "message_id": 2,
            "date": now_sec,
            "chat": {"id": 44002, "type": "private"},
            "from": {"id": 44002, "is_bot": false, "first_name": "Stranger2"},
            "text": "Admin request",
            "document": {
                "file_id": "should_never_fetch_admins",
                "file_unique_id": "u_adm",
                "file_name": "doc.pdf",
                "mime_type": "application/pdf",
                "file_size": 512
            }
        }
    }])])));
    let m_q = Arc::clone(&members_queue);
    let a_q = Arc::clone(&admins_queue);

    let stand_in = FakeTelegramStandIn::start(Arc::new(move |req| {
        if req.path.ends_with("/getMe") {
            MockResp::json(
                200,
                json!({"ok": true, "result": {"id": 2000, "is_bot": true, "first_name": "ClosedBot"}}),
            )
        } else if req.path.ends_with("/getUpdates") && req.path.contains(token_members) {
            let batch = m_q.lock().unwrap().pop_front().unwrap_or_else(|| json!([]));
            MockResp::json(200, json!({"ok": true, "result": batch}))
        } else if req.path.ends_with("/getUpdates") && req.path.contains(token_admins) {
            let batch = a_q.lock().unwrap().pop_front().unwrap_or_else(|| json!([]));
            MockResp::json(200, json!({"ok": true, "result": batch}))
        } else if req.path.ends_with("/sendMessage") {
            MockResp::json(
                200,
                json!({"ok": true, "result": {"message_id": 99, "date": 1766350010, "chat": {"id": 44001, "type": "private"}}}),
            )
        } else {
            MockResp::json(200, json!({"ok": true, "result": {}}))
        }
    }))
    .unwrap();

    let mut c = Company::new("");
    telegram_company_home(
        &c.env,
        "tg-members",
        &[("TG_TOKEN", token_members)],
        "{connectors: {telegram: {handle: '@tg-members', admit: members, bot_token: '${TG_TOKEN}'}}}",
    );
    telegram_company_home(
        &c.env,
        "tg-admins",
        &[("TG_TOKEN", token_admins)],
        "{connectors: {telegram: {handle: '@tg-admins', admit: admins_only, bot_token: '${TG_TOKEN}'}}}",
    );
    c.env.set_env(API_URL_SETTING, &stand_in.base_url);
    c.run();

    // Wait for both fixed refusals to be posted to Telegram
    wait(
        "both workspace-only Telegram connectors to post fixed refusals",
        || {
            let sent: Vec<String> = stand_in
                .requests()
                .into_iter()
                .filter(|r| r.path.ends_with("/sendMessage"))
                .map(|r| r.body)
                .collect();
            sent.iter().any(|b| b.contains("44001")) && sent.iter().any(|b| b.contains("44002"))
        },
    );

    // Zero sessions started and zero getFile / download calls made
    assert!(
        c.sessions().is_empty(),
        "refused Telegram senders must not start sessions"
    );
    let fetch_calls = stand_in
        .requests()
        .into_iter()
        .filter(|r| r.path.contains("/getFile") || r.path.contains("/file/"))
        .count();
    assert_eq!(
        fetch_calls, 0,
        "refused senders must trigger zero attachment fetches"
    );
}

// spec: project/instrukt/spec/feature/company/telegram-conversations UC-TG5
#[test]
fn multiple_named_telegram_bots_in_one_company_keep_isolated_identities_and_rate_limits() {
    let sales_token = "3001:SALES_BOT_TOKEN";
    let support_token = "3002:SUPPORT_BOT_TOKEN";
    let now_sec = jiff::Timestamp::now().as_second();

    let sales_rate_limited_once = Arc::new(AtomicBool::new(false));
    let sales_rl_bg = Arc::clone(&sales_rate_limited_once);
    let support_queue = Arc::new(Mutex::new(VecDeque::from([json!([{
        "update_id": 601,
        "message": {
            "message_id": 1,
            "date": now_sec,
            "chat": {"id": 55002, "type": "private"},
            "from": {"id": 55002, "is_bot": false, "first_name": "SupportUser"},
            "text": "Hello support bot"
        }
    }])])));
    let sales_queue = Arc::new(Mutex::new(VecDeque::from([json!([{
        "update_id": 701,
        "message": {
            "message_id": 1,
            "date": now_sec,
            "chat": {"id": 55001, "type": "private"},
            "from": {"id": 55001, "is_bot": false, "first_name": "SalesUser"},
            "text": "Hello sales bot"
        }
    }])])));
    let sup_q = Arc::clone(&support_queue);
    let sal_q = Arc::clone(&sales_queue);

    let stand_in = FakeTelegramStandIn::start(Arc::new(move |req| {
        if req.path.ends_with("/getMe") && req.path.contains(sales_token) {
            MockResp::json(
                200,
                json!({"ok": true, "result": {"id": 3001, "is_bot": true, "first_name": "SalesBot", "username": "acme_sales_bot"}}),
            )
        } else if req.path.ends_with("/getMe") && req.path.contains(support_token) {
            MockResp::json(
                200,
                json!({"ok": true, "result": {"id": 3002, "is_bot": true, "first_name": "SupportBot", "username": "acme_support_bot"}}),
            )
        } else if req.path.ends_with("/getUpdates") && req.path.contains(sales_token) {
            // Rate-limit ONLY the sales bot on its first poll with a short retry_after so
            // support serves immediately while sales waits, then sales recovers and serves too.
            if !sales_rl_bg.swap(true, Ordering::SeqCst) {
                MockResp::json(
                    429,
                    json!({"ok": false, "error_code": 429, "description": "Too Many Requests", "parameters": {"retry_after": 2}}),
                )
            } else {
                let batch = sal_q
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .pop_front();
                match batch {
                    Some(items) => MockResp::json(200, json!({"ok": true, "result": items})),
                    None => {
                        if req.body.contains("\"timeout\":25") {
                            thread::sleep(Duration::from_millis(40));
                        }
                        MockResp::json(200, json!({"ok": true, "result": []}))
                    }
                }
            }
        } else if req.path.ends_with("/getUpdates") && req.path.contains(support_token) {
            let batch = sup_q
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .pop_front();
            match batch {
                Some(items) => MockResp::json(200, json!({"ok": true, "result": items})),
                None => {
                    if req.body.contains("\"timeout\":25") {
                        thread::sleep(Duration::from_millis(40));
                    }
                    MockResp::json(200, json!({"ok": true, "result": []}))
                }
            }
        } else if req.path.ends_with("/sendMessage") {
            let chat_id = if req.path.contains(sales_token) {
                55001
            } else {
                55002
            };
            MockResp::json(
                200,
                json!({"ok": true, "result": {"message_id": 10, "date": now_sec + 1, "chat": {"id": chat_id, "type": "private"}}}),
            )
        } else {
            MockResp::json(200, json!({"ok": true, "result": []}))
        }
    }))
    .unwrap();

    let mut c = Company::new("");
    telegram_company_home(
        &c.env,
        "tg-multi",
        &[
            ("SALES_TOKEN", sales_token),
            ("SUPPORT_TOKEN", support_token),
        ],
        "{connectors: {sales: {kind: telegram, handle: '@sales', bot_token: '${SALES_TOKEN}'}, support: {kind: telegram, handle: '@support', bot_token: '${SUPPORT_TOKEN}'}}}",
    );
    c.env.set_env(API_URL_SETTING, &stand_in.base_url);
    c.run();

    // Support connects, receives its private message, and posts through its own bot while sales
    // hits its 429 rate limit.
    wait(
        "support Telegram bot to post reply through its own token",
        || {
            stand_in.requests().into_iter().any(|r| {
                r.path.contains(support_token)
                    && r.path.ends_with("/sendMessage")
                    && r.body.contains("55002")
            })
        },
    );
    assert!(
        sales_rate_limited_once.load(Ordering::SeqCst),
        "sales bot should have encountered 429 rate limit"
    );

    // Once sales's 2-second retry_after passes, sales reconnects, receives its own private
    // message, and posts strictly through its own bot token without colliding with support.
    wait(
        "sales Telegram bot to recover and post through its own token",
        || {
            stand_in.requests().into_iter().any(|r| {
                r.path.contains(sales_token)
                    && r.path.ends_with("/sendMessage")
                    && r.body.contains("55001")
            })
        },
    );

    let all_sends: Vec<RecordedReq> = stand_in
        .requests()
        .into_iter()
        .filter(|r| r.path.ends_with("/sendMessage"))
        .collect();
    assert!(
        all_sends
            .iter()
            .filter(|r| r.path.contains(support_token))
            .all(|r| r.body.contains("55002") && !r.body.contains("55001")),
        "support bot must post only to its own chat: {all_sends:?}"
    );
    assert!(
        all_sends
            .iter()
            .filter(|r| r.path.contains(sales_token))
            .all(|r| r.body.contains("55001") && !r.body.contains("55002")),
        "sales bot must post only to its own chat: {all_sends:?}"
    );
    assert_eq!(
        connector_state(&c, "tg-multi", "support"),
        Some(ConnectionState::Connected)
    );
    assert_eq!(
        connector_state(&c, "tg-multi", "sales"),
        Some(ConnectionState::Connected)
    );
}

#[test]
fn telegram_config_schema_and_validation_enforce_secret_reference_and_multi_bot_shape() {
    let env = TestEnv::new();
    let here = env.path("");
    let secret = "9001:NEVER_PRINT_IN_SCHEMA_OR_DIAGNOSTICS";

    std::fs::create_dir_all(env.instrukt_home()).unwrap();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nnats:\n  local:\n    url: nats://127.0.0.1:4222\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    publish_company_procedure(&env);

    env.run(&here, ["config", "init", "--company", "tg-cfg"])
        .success();
    env.place_company_project("tg-cfg");
    env.instrukt(&here)
        .args(["secrets", "set", "TG_PRIMARY_TOKEN", "--company", "tg-cfg"])
        .write_stdin(secret)
        .assert()
        .success();
    env.instrukt(&here)
        .args(["secrets", "set", "TG_SALES_TOKEN", "--company", "tg-cfg"])
        .write_stdin("9002:SECOND_BOT_SECRET")
        .assert()
        .success();

    // Schema documents `bot_token` and BotFather setup without leaking secret values
    let schema = env
        .run(
            &here,
            [
                "config",
                "schema",
                "--company",
                "tg-cfg",
                "connectors.telegram",
            ],
        )
        .success();
    let schema_text = String::from_utf8(schema.get_output().stdout.clone()).unwrap();
    assert!(schema_text.contains("connectors.telegram.bot_token"));
    assert!(schema_text.contains("BotFather"));
    assert!(schema_text.contains("public_visitors"));
    assert!(!schema_text.contains(secret));

    // Literal bot_token is rejected by configuration validation
    let rev = String::from_utf8(
        env.run(
            &here,
            ["config", "get", "--company", "tg-cfg", "--revision"],
        )
        .success()
        .get_output()
        .stdout
        .clone(),
    )
    .unwrap();
    env.run(
        &here,
        [
            "config",
            "patch",
            "--company",
            "tg-cfg",
            "--revision",
            rev.trim(),
            "--yaml",
            "{connectors: {telegram: {handle: '@support', bot_token: '123456:LITERAL_NOT_ALLOWED'}}}",
        ],
    )
    .failure();

    // Valid secret-referenced multi-bot declaration passes patch + validate
    env.run(
        &here,
        [
            "config",
            "patch",
            "--company",
            "tg-cfg",
            "--revision",
            rev.trim(),
            "--yaml",
            "{connectors: {telegram: {handle: '@support', admit: members, bot_token: '${TG_PRIMARY_TOKEN}'}, sales: {kind: telegram, handle: '@sales', admit: admins_only, bot_token: '${TG_SALES_TOKEN}'}}}",
        ],
    )
    .success();

    env.run(&here, ["config", "validate", "--company", "tg-cfg"])
        .success();
}
