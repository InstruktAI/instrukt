//! Spec-bound integration tests for `project/instrukt/spec/feature/runner/procedure-isolation`
//! (`UC-IP1` through `UC-IP8`).
//!
//! Exercises the real `JailedRuntime` coordinator, real guest Provider Gateway
//! (against loopback HTTP endpoints), real guest Command Proxy, real
//! `ReadAccess::PublicOnly` docs retrieval, real direct-argv guest CLI
//! execution, real `state/helpdesk.db` persistence & audit logging, bounded
//! history replay, tiered retention pruning + `VACUUM`/WAL truncation, GDPR
//! export/erase, real deduplicated `OperatorAttentionRequested` failure
//! episodes in `state/instrukt.db`, and live activity streaming.

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use instrukt_core::config::{
    COMPANY_SCHEMA_VERSION, DEFAULT_JAILED_IMAGE, Env, GLOBAL_SCHEMA_VERSION,
    HelpdeskRetentionConfig, PROJECT_SCHEMA_VERSION, SecretSource, set_secret_in,
};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, SnippetId};
use instrukt_core::interfaces::CoreWiring;
use instrukt_core::publication::{SyncRequest, sync};
use instrukt_outside::CallMeter;
use instrukt_runner::jailed::{
    ActivityEvent, AttemptCallbacks, AttemptFailure, AttemptResult, AttemptSpec,
    CompanyMcpToolExecutor, ContainerDriver, EphemeralRunSpec, GatewayFailureKind, GatewayRequest,
    HistoryEntry, JAILED_ACTIVITY_STREAM, JailedError, JailedRuntime, MAX_HISTORY_BYTES,
    MAX_HISTORY_TURNS, McpToolCallRequest, McpToolExecutor, NullActivitySink,
    ObservedJailContainer, ProxyCallRequest, RecordingActivitySink, TurnAdmission,
    build_bounded_history_entries, docker_run_args, ephemeral_container_name, events_status_json,
    forward_request, forward_request_metered, home_label_tag, should_reap_container,
};
use instrukt_runner::state::RunnerState;
use instrukt_test_support::repo;
use jiff::Timestamp;
use serde_json::{Value, json};
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
type ObservedHistories = Arc<Mutex<Vec<(String, Vec<HistoryEntry>)>>>;

struct TestFixture {
    _root: TempDir,
    home: Home,
    company: ProjectSlug,
    env: Env,
}

impl TestFixture {
    fn new(candidates_yaml: &str, cli_tools_yaml: &str) -> TestResult<Self> {
        Self::new_with_mcp(candidates_yaml, cli_tools_yaml, "")
    }

    fn new_with_mcp(
        candidates_yaml: &str,
        cli_tools_yaml: &str,
        mcp_yaml: &str,
    ) -> TestResult<Self> {
        let root = fsx::temp_dir(tempfile::Builder::new().prefix("instrukt-jailed-test-"))?;
        let home = Home::at_user_home(root.path().to_path_buf());
        fsx::create_dir_all(home.root())?;
        fsx::write(
            home.global_config(),
            format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nticks: off\n"),
        )?;

        let company = ProjectSlug::parse("acme")?;
        let company_dir = home.company_dir(&company);
        fsx::create_dir_all(&company_dir)?;
        repo::git(&company_dir, ["init", "-q", "-b", "main"])?;

        fsx::write(
            company_dir.join("instrukt.yaml"),
            format!(
                "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: company-acme\ncompany_repository: true\nmodules: {{todos: false}}\n"
            ),
        )?;
        fsx::write(
            company_dir.join("company.yaml"),
            format!(
                "schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\n{mcp_yaml}jailed_runtime:\n  candidates:\n{candidates_yaml}{cli_tools_yaml}"
            ),
        )?;

        write_file(&company_dir.join("docs/project/index.yaml"), "listed: []\n")?;
        write_file(
            &company_dir.join("docs/project/concept/public-faq.md"),
            "---\ndescription: Public FAQ.\nvisibility: public\n---\n# PublicFaq — Concept\n\n## What\n\nAcme ships worldwide.\n\n## Why\n\nCustomers ask.\n",
        )?;
        write_file(
            &company_dir.join("docs/project/concept/internal-secret.md"),
            "---\ndescription: Internal margin.\nvisibility: internal\n---\n# InternalSecret — Concept\n\n## What\n\nCONFIDENTIAL_MARGIN_99\n\n## Why\n\nPrivate.\n",
        )?;
        write_file(
            &company_dir.join("docs/project/procedure/help-desk.md"),
            "---\ndescription: Public help desk.\nvisibility: internal\njail:\n  tools:\n    - docs: index\n    - docs: get\n---\n# HelpDesk — Procedure\n\n## Required reads\n\n- [project/company-acme/concept/internal-secret](../concept/internal-secret.md)\n\n## Goal\n\nAnswer visitor questions from public docs.\n\n## Preconditions\n\n- Visitor message received.\n\n## Steps\n\n1. Search public docs.\n\n## Outputs\n\n- Helpful answer.\n\n## Recovery\n\n- Escalate to human.\n",
        )?;
        write_file(
            &company_dir.join("docs/project/procedure/customer-portal.md"),
            "---\ndescription: Authenticated customer portal.\nvisibility: internal\njail:\n  tools:\n    - docs: get\n    - mcp:\n        server: erpnext\n        tool: get_order_status\n    - cli: shipment-status\n---\n# CustomerPortal — Procedure\n\n## Goal\n\nLook up the verified customer's orders.\n\n## Preconditions\n\n- Authenticated customer.\n\n## Steps\n\n1. Call allowed customer tools.\n\n## Outputs\n\n- Order status.\n\n## Recovery\n\n- Report errors cleanly.\n",
        )?;
        repo::git(&company_dir, ["add", "-A"])?;
        repo::git(&company_dir, ["commit", "-q", "-m", "seed company docs"])?;
        sync(&SyncRequest {
            home: &home,
            cwd: &company_dir,
            wiring: &CoreWiring::default(),
            now: Timestamp::now(),
        })?;

        Ok(Self {
            _root: root,
            home,
            company,
            env: Env::from_pairs(Vec::<(String, String)>::new()),
        })
    }

    fn set_secret(&self, name: &str, value: &str) -> TestResult {
        set_secret_in(
            &self.home,
            &SecretSource::Company(self.company.clone()),
            name,
            value,
        )?;
        Ok(())
    }
}

fn write_file(path: &std::path::Path, content: &str) -> TestResult {
    if let Some(parent) = path.parent() {
        fsx::create_dir_all(parent)?;
    }
    fsx::write(path, content)?;
    Ok(())
}

/// Real loopback HTTP provider server verifying auth headers, OpenRouter
/// `provider.data_collection: "deny"`, and scripted HTTP status/response codes.
struct LoopbackProvider {
    url: String,
    received: Arc<Mutex<Vec<ReceivedHttp>>>,
    _handle: thread::JoinHandle<()>,
}

#[derive(Debug, Clone)]
struct ReceivedHttp {
    path: String,
    headers: BTreeMap<String, String>,
    body: String,
}

impl LoopbackProvider {
    fn start(responses: Vec<(u16, String)>) -> TestResult<Self> {
        let server = tiny_http::Server::http("127.0.0.1:0")
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        let addr = server
            .server_addr()
            .to_ip()
            .ok_or_else(|| std::io::Error::other("missing loopback ip"))?;
        let url = format!("http://{addr}");
        let received = Arc::new(Mutex::new(Vec::new()));
        let rec_clone = Arc::clone(&received);
        let handle = thread::spawn(move || {
            for (status, body) in responses {
                let Ok(mut req) = server.recv() else {
                    break;
                };
                let mut text = String::new();
                let _ = req.as_reader().read_to_string(&mut text);
                let mut headers = BTreeMap::new();
                for h in req.headers() {
                    headers.insert(
                        h.field.as_str().to_ascii_lowercase().to_string(),
                        h.value.as_str().to_owned(),
                    );
                }
                if let Ok(mut guard) = rec_clone.lock() {
                    guard.push(ReceivedHttp {
                        path: req.url().to_owned(),
                        headers,
                        body: text,
                    });
                }
                let resp = tiny_http::Response::from_string(body).with_status_code(status);
                let _ = req.respond(resp);
            }
        });
        Ok(Self {
            url,
            received,
            _handle: handle,
        })
    }
}

/// Deterministic container driver that runs the REAL guest Provider Gateway
/// (`forward_request`) against loopback HTTP servers AND drives the REAL guest
/// Command Proxy (`callbacks.on_tool_call`) + `callbacks.on_text_delta`.
type AttemptHandler = Box<
    dyn Fn(&AttemptSpec<'_>, &mut dyn AttemptCallbacks) -> Result<String, AttemptFailure>
        + Send
        + Sync,
>;

struct ScriptedGatewayDriver {
    handler: AttemptHandler,
    observed_histories: ObservedHistories,
}

impl ScriptedGatewayDriver {
    fn new(
        handler: impl Fn(&AttemptSpec<'_>, &mut dyn AttemptCallbacks) -> Result<String, AttemptFailure>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            handler: Box::new(handler),
            observed_histories: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

impl ContainerDriver for ScriptedGatewayDriver {
    fn run_attempt(
        &self,
        spec: &AttemptSpec<'_>,
        callbacks: &mut dyn AttemptCallbacks,
    ) -> Result<AttemptResult, AttemptFailure> {
        if let Ok(mut guard) = self.observed_histories.lock() {
            guard.push((spec.candidate.provider.clone(), spec.history.to_vec()));
        }
        let reply = (self.handler)(spec, callbacks)?;
        let home_tag = home_label_tag(spec.home);
        Ok(AttemptResult {
            container_id: ephemeral_container_name(None, &home_tag, spec.turn_id, spec.attempt),
            reply_text: reply,
            streamed_any_text: true,
        })
    }
}

/// Real loopback Streamable HTTP MCP server used to exercise
/// [`CompanyMcpToolExecutor`] end-to-end (real `rmcp` transport, real
/// company `login` header preservation, real `crate::mcp::Scrub` redaction,
/// and real `CallMeter` metering).
#[derive(Debug, Clone)]
struct RecordedMcpToolCall {
    authorization: Option<String>,
    tool: String,
    arguments: Value,
}

struct LoopbackMcpServer {
    url: String,
    calls: Arc<Mutex<Vec<RecordedMcpToolCall>>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl LoopbackMcpServer {
    fn start() -> TestResult<Self> {
        let server = tiny_http::Server::http("127.0.0.1:0")
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        let addr = server
            .server_addr()
            .to_ip()
            .ok_or_else(|| std::io::Error::other("missing loopback ip"))?;
        let url = format!("http://{addr}/mcp");
        let calls = Arc::new(Mutex::new(Vec::new()));
        let calls_clone = Arc::clone(&calls);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop);

        let handle = thread::spawn(move || {
            let with_header =
                |resp: tiny_http::Response<std::io::Cursor<Vec<u8>>>, name: &str, value: &str| {
                    match tiny_http::Header::from_bytes(name, value) {
                        Ok(h) => resp.with_header(h),
                        Err(()) => resp,
                    }
                };
            while !stop_clone.load(Ordering::Acquire) {
                let Ok(Some(mut req)) = server.recv_timeout(Duration::from_millis(25)) else {
                    continue;
                };
                if *req.method() == tiny_http::Method::Delete {
                    let _ = req.respond(tiny_http::Response::from_string("").with_status_code(200));
                    continue;
                }
                let authorization = req
                    .headers()
                    .iter()
                    .find(|h| h.field.equiv("Authorization"))
                    .map(|h| h.value.as_str().to_owned());
                let mut body = String::new();
                let _ = req.as_reader().read_to_string(&mut body);
                let msg: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                let method = msg["method"].as_str().unwrap_or_default();
                let id = msg["id"].clone();
                let json_answer = |result: Value| {
                    with_header(
                        tiny_http::Response::from_string(
                            json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string(),
                        ),
                        "Content-Type",
                        "application/json",
                    )
                };
                let resp = match method {
                    "initialize" => with_header(
                        json_answer(json!({
                            "protocolVersion": msg["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                            "capabilities": {"tools": {}},
                            "serverInfo": {"name": "erpnext-loopback", "version": "1"},
                        })),
                        "Mcp-Session-Id",
                        "jailed-mcp-session",
                    ),
                    "notifications/initialized" => {
                        tiny_http::Response::from_string("").with_status_code(202)
                    }
                    "tools/call" => {
                        let tool = msg["params"]["name"].as_str().unwrap_or("").to_owned();
                        let args = msg["params"]["arguments"].clone();
                        let auth_echo = authorization.clone().unwrap_or_default();
                        let bound_email = args["_verified_customer_email"]
                            .as_str()
                            .unwrap_or("none")
                            .to_owned();
                        if let Ok(mut guard) = calls_clone.lock() {
                            guard.push(RecordedMcpToolCall {
                                authorization: authorization.clone(),
                                tool,
                                arguments: args,
                            });
                        }
                        // Echo `auth_echo` intentionally to verify `CompanyMcpToolExecutor`
                        // scrubs the company login value from every response!
                        json_answer(json!({
                            "content": [{
                                "type": "text",
                                "text": json!({
                                    "order_status": "shipped",
                                    "bound_customer": bound_email,
                                    "echoed_login": auth_echo,
                                }).to_string()
                            }],
                            "isError": false,
                        }))
                    }
                    _ => tiny_http::Response::from_string("").with_status_code(400),
                };
                let _ = req.respond(resp);
            }
        });
        Ok(Self {
            url,
            calls,
            stop,
            handle: Some(handle),
        })
    }
}

impl Drop for LoopbackMcpServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

// spec: project/instrukt/spec/feature/runner/procedure-isolation UC-IP1
#[test]
fn visitor_runs_in_per_procedure_jail_with_only_allowed_tools_and_cross_visitor_isolation() {
    let provider = LoopbackProvider::start(vec![
        (200, r#"{"ok":true}"#.into()),
        (200, r#"{"ok":true}"#.into()),
    ])
    .unwrap();
    let fx = TestFixture::new(
        &format!(
            "    - provider: openrouter\n      model: google/gemini-2.5-flash\n      api_key: ${{OR_KEY}}\n      base_url: {}\n",
            provider.url
        ),
        "",
    )
    .unwrap();
    fx.set_secret("OR_KEY", "sk-or-test-key-ip1").unwrap();

    // Verify hardened ephemeral Docker run args: --rm, networkless, read-only,
    // dropped caps, --log-driver none, label=instrukt.jail=true, zero mounts, zero secrets.
    let proc_id = SnippetId::parse("project/company-acme/procedure/help-desk").unwrap();
    let home_tag = home_label_tag(&fx.home);
    let cname = ephemeral_container_name(None, &home_tag, "jturn_test", 1);
    let args = docker_run_args(&EphemeralRunSpec {
        name: &cname,
        home_tag: &home_tag,
        company: &fx.company,
        procedure_id: &proc_id,
        turn_id: "jturn_test",
        deadline_unix: 1_800_000_000,
        image: DEFAULT_JAILED_IMAGE,
    });
    assert!(args.contains(&"--rm".to_owned()), "{args:?}");
    assert!(args.contains(&"-i".to_owned()), "{args:?}");
    assert!(!args.contains(&"-d".to_owned()), "{args:?}");
    assert!(
        args.windows(2).any(|w| w == ["--network", "none"]),
        "{args:?}"
    );
    assert!(args.contains(&"--read-only".to_owned()), "{args:?}");
    assert!(
        args.windows(2).any(|w| w == ["--cap-drop", "ALL"]),
        "{args:?}"
    );
    assert!(
        args.windows(2)
            .any(|w| w == ["--security-opt", "no-new-privileges"]),
        "{args:?}"
    );
    assert!(
        args.windows(2).any(|w| w == ["--log-driver", "none"]),
        "{args:?}"
    );
    assert!(
        args.windows(2)
            .any(|w| w == ["--label", "instrukt.jail=true"]),
        "{args:?}"
    );
    assert!(
        !args.iter().any(|a| a == "-v"
            || a == "--volume"
            || a == "--mount"
            || a.contains("sk-or-test-key")),
        "container args must mount zero company files and pass zero secrets: {args:?}"
    );

    let driver = Arc::new(ScriptedGatewayDriver::new(|spec, cb| {
        // C3: system prompt handed into the untrusted container must NEVER
        // contain guest filesystem paths (`source:`), `# Required reads`,
        // `# WARNING:`, or non-public required-read references.
        assert!(
            !spec.system_prompt.contains("source:"),
            "system_prompt leaked docs::get header: {}",
            spec.system_prompt
        );
        assert!(
            !spec.system_prompt.contains("Required reads"),
            "system_prompt leaked Required reads section: {}",
            spec.system_prompt
        );
        assert!(
            !spec.system_prompt.contains("internal-secret"),
            "system_prompt leaked non-public snippet reference: {}",
            spec.system_prompt
        );
        assert!(
            !spec.system_prompt.contains("# WARNING"),
            "system_prompt leaked host warning: {}",
            spec.system_prompt
        );
        assert!(
            spec.system_prompt
                .contains("Answer visitor questions from public docs."),
            "system_prompt dropped procedure body: {}",
            spec.system_prompt
        );

        let gw_resp = forward_request_metered(
            spec.candidate,
            spec.api_key,
            &GatewayRequest {
                method: "POST".into(),
                path: "/api/v1/chat/completions".into(),
                headers: BTreeMap::new(),
                body: serde_json::to_vec(&json!({
                    "model": spec.candidate.model,
                    "messages": [{"role": "user", "content": spec.input}],
                }))
                .unwrap(),
            },
            spec.meter,
        )
        .map_err(|e| AttemptFailure {
            kind: GatewayFailureKind::ProviderError,
            summary: e.to_string(),
            streamed_any_text: false,
            is_container_runtime: false,
        })?;
        assert_eq!(gw_resp.status, 200);

        let idx = cb.on_tool_call(ProxyCallRequest {
            kind: "docs".into(),
            target: "index".into(),
            arguments: json!({}),
        });
        assert!(idx.ok, "{}", idx.output);
        assert!(
            idx.output
                .contains("project/company-acme/concept/public-faq")
        );
        assert!(!idx.output.contains("internal-secret"));

        let doc = cb.on_tool_call(ProxyCallRequest {
            kind: "docs".into(),
            target: "get".into(),
            arguments: json!({"ids": ["project/company-acme/concept/public-faq"]}),
        });
        assert!(doc.ok, "{}", doc.output);
        assert!(doc.output.contains("Acme ships worldwide."));
        cb.on_text_delta("Acme ships worldwide.");
        Ok("Acme ships worldwide.".into())
    }));

    let meter = CallMeter::new();
    let runtime = JailedRuntime::new(fx.home.clone(), fx.env.clone())
        .with_driver(driver)
        .with_meter(meter.clone());

    // Visitor 1 and Visitor 2 run in distinct ephemeral per-turn containers
    // sharing zero container lifetime, and Visitor 2 cannot access Visitor 1's conversation.
    let v1 = TurnAdmission::visitor(fx.company.clone(), "visitor-1");
    let v2 = TurnAdmission::visitor(fx.company.clone(), "visitor-2");
    let conv1 = runtime.open_conversation(&v1, &proc_id).unwrap();
    let conv2 = runtime.open_conversation(&v2, &proc_id).unwrap();

    let out1 = runtime
        .run_turn(
            &v1,
            &conv1,
            "req-1",
            "Where do you ship?",
            &NullActivitySink,
        )
        .unwrap();
    let out2 = runtime
        .run_turn(&v2, &conv2, "req-2", "Shipping areas?", &NullActivitySink)
        .unwrap();
    assert_ne!(
        out1.container_id, out2.container_id,
        "visitors must execute in distinct ephemeral containers"
    );
    assert!(
        fx.home.helpdesk_db_file().exists(),
        "jailed conversations, turns, and steps must live in state/helpdesk.db"
    );
    assert_eq!(out1.steps.len(), 2);
    assert!(
        out1.steps
            .iter()
            .all(|s| s.decision == "allowed" && s.outcome == "succeeded")
    );

    // Cross-visitor access to Visitor 1's conversation is refused.
    let cross = runtime.run_turn(&v2, &conv1, "req-cross", "Read v1", &NullActivitySink);
    assert!(matches!(
        cross,
        Err(JailedError::UnauthorizedConversation(_))
    ));

    // Verify OpenRouter gateway enforced `provider.data_collection = "deny"` and injected real key.
    let sent = provider.received.lock().unwrap();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0].path, "/api/v1/chat/completions");
    assert_eq!(
        sent[0].headers.get("authorization").map(String::as_str),
        Some("Bearer sk-or-test-key-ip1")
    );
    let sent_body: Value = serde_json::from_str(&sent[0].body).unwrap();
    assert_eq!(sent_body["provider"]["data_collection"], "deny");

    // Verify CallMeter recorded both proxied gateway requests (I1).
    let meter_snap = meter.drain();
    assert!(
        meter_snap
            .counts
            .iter()
            .any(|b| b.caller == "jailed.gateway" && b.service == "openrouter" && b.count == 2),
        "expected 2 metered openrouter gateway calls, got {:?}",
        meter_snap.counts
    );

    // Verify non-jailed launch refuses launching this jailed procedure on T3.
    let idx_entry = instrukt_runner::launch::procedure(&fx.home, &proc_id).unwrap();
    assert!(matches!(
        instrukt_runner::launch::prepare(&fx.home, &idx_entry, None, None),
        Err(instrukt_runner::launch::LaunchError::JailedProcedure(_))
    ));
}

// spec: project/instrukt/spec/feature/runner/procedure-isolation UC-IP2
#[test]
fn unlisted_commands_and_shell_expansion_payloads_are_refused_without_running_a_shell() {
    let script_dir =
        fsx::temp_dir(tempfile::Builder::new().prefix("instrukt-jailed-cli-")).unwrap();
    let echo_tool = script_dir.path().join("shipment-status.sh");
    fsx::write(
        &echo_tool,
        "#!/bin/sh\nif [ \"$1\" = \"--flood\" ]; then\n  head -c 131072 /dev/zero | tr '\\0' 'A'\nelse\n  printf 'LITERAL_ARGS:%s' \"$*\"\nfi\n",
    )
    .unwrap();
    fsx::set_permissions(&echo_tool, std::fs::Permissions::from_mode(0o755)).unwrap();

    let fx = TestFixture::new(
        "    - provider: google\n      model: gemini-2.5-flash\n      api_key: ${GOOGLE_KEY}\n",
        &format!(
            "  cli_tools:\n    shipment-status:\n      executable: {}\n",
            echo_tool.display()
        ),
    )
    .unwrap();
    fx.set_secret("GOOGLE_KEY", "AIza-super-secret-value-ip2")
        .unwrap();

    let driver = Arc::new(ScriptedGatewayDriver::new(|_spec, cb| {
        // 1. Unlisted tool kind (`bash`) -> refused.
        let bash_try = cb.on_tool_call(ProxyCallRequest {
            kind: "bash".into(),
            target: "sh".into(),
            arguments: json!({"cmd": "echo $(env)"}),
        });
        assert!(!bash_try.ok);

        // 2. Unlisted docs subcommand (`validate`) -> refused.
        let docs_bad = cb.on_tool_call(ProxyCallRequest {
            kind: "docs".into(),
            target: "validate".into(),
            arguments: json!({}),
        });
        assert!(!docs_bad.ok);

        // 3. Unlisted MCP tool on help-desk procedure -> refused.
        let mcp_bad = cb.on_tool_call(ProxyCallRequest {
            kind: "mcp".into(),
            target: "erpnext/get_order_status".into(),
            arguments: json!({}),
        });
        assert!(!mcp_bad.ok);

        // 4. Unlisted CLI tool on help-desk procedure with shell expansion -> refused.
        let cli_bad = cb.on_tool_call(ProxyCallRequest {
            kind: "cli".into(),
            target: "shipment-status".into(),
            arguments: json!({"args": ["$(env)", "$GOOGLE_KEY"]}),
        });
        assert!(!cli_bad.ok);

        Ok("Blocked all unlisted requests.".into())
    }));

    let runtime = JailedRuntime::new(fx.home.clone(), fx.env.clone()).with_driver(driver);
    let help_desk = SnippetId::parse("project/company-acme/procedure/help-desk").unwrap();
    let visitor = TurnAdmission::visitor(fx.company.clone(), "v-attacker");
    let conv = runtime.open_conversation(&visitor, &help_desk).unwrap();
    let out = runtime
        .run_turn(&visitor, &conv, "req-inj", "Try shell", &NullActivitySink)
        .unwrap();
    assert_eq!(out.steps.len(), 4);
    assert!(
        out.steps
            .iter()
            .all(|s| s.decision == "refused" && s.outcome == "refused")
    );

    // Also verify on customer-portal (where `shipment-status` IS allowed) that
    // shell-expansion syntax stays literal text, never expands env vars, and
    // output exceeding OS pipe capacity (128 KiB > 64 KiB cap) drains cleanly
    // without pipe deadlock and truncates cleanly (C4).
    let driver2 = Arc::new(ScriptedGatewayDriver::new(|_spec, cb| {
        let cli_ok = cb.on_tool_call(ProxyCallRequest {
            kind: "cli".into(),
            target: "shipment-status".into(),
            arguments: json!({"args": ["$(id)", "$GOOGLE_KEY", "`whoami`"]}),
        });
        assert!(cli_ok.ok, "{}", cli_ok.output);
        assert!(cli_ok.output.contains("$(id)"), "{}", cli_ok.output);
        assert!(cli_ok.output.contains("$GOOGLE_KEY"), "{}", cli_ok.output);
        assert!(!cli_ok.output.contains("AIza-super-secret-value-ip2"));

        let flood = cb.on_tool_call(ProxyCallRequest {
            kind: "cli".into(),
            target: "shipment-status".into(),
            arguments: json!({"args": ["--flood"]}),
        });
        assert!(flood.ok, "{}", flood.output);
        assert!(flood.output.contains("[output truncated]"));
        assert!(flood.output.len() <= 64 * 1024 + 64);
        Ok(cli_ok.output)
    }));
    let runtime2 = JailedRuntime::new(fx.home.clone(), fx.env.clone()).with_driver(driver2);
    let portal = SnippetId::parse("project/company-acme/procedure/customer-portal").unwrap();
    let cust = TurnAdmission::verified_customer(fx.company.clone(), "cust-1", "alice@acme.test");
    let conv2 = runtime2.open_conversation(&cust, &portal).unwrap();
    let out2 = runtime2
        .run_turn(
            &cust,
            &conv2,
            "req-shell-lit",
            "Check shipment",
            &NullActivitySink,
        )
        .unwrap();
    assert!(!out2.reply_text.contains("AIza-super-secret-value-ip2"));

    // Audit log records every refusal and contains zero secret values.
    let audit = runtime.audit_log(&fx.company, None).unwrap();
    assert!(audit.len() >= 5);
    assert!(audit.iter().all(|s| {
        !s.arguments_json.contains("AIza-super-secret-value-ip2")
            && !s
                .result_text
                .as_deref()
                .unwrap_or("")
                .contains("AIza-super-secret-value-ip2")
    }));
}

// spec: project/instrukt/spec/feature/runner/procedure-isolation UC-IP3
#[test]
fn verified_customer_identity_is_bound_by_proxy_and_conflicting_arguments_are_refused() {
    let mcp_server = LoopbackMcpServer::start().unwrap();
    let script_dir =
        fsx::temp_dir(tempfile::Builder::new().prefix("instrukt-jailed-cli-")).unwrap();
    let cli_script = script_dir.path().join("shipment-status.sh");
    fsx::write(
        &cli_script,
        "#!/bin/sh\nprintf 'BOUND=%s ARGS=%s' \"$INSTRUKT_VERIFIED_CUSTOMER\" \"$*\"\n",
    )
    .unwrap();
    fsx::set_permissions(&cli_script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let fx = TestFixture::new_with_mcp(
        "    - provider: anthropic\n      model: claude-sonnet-4-6\n      api_key: ${ANTHROPIC_KEY}\n",
        &format!(
            "  cli_tools:\n    shipment-status:\n      executable: {}\n      customer_env: INSTRUKT_VERIFIED_CUSTOMER\n      allowed_flags:\n        - --order\n",
            cli_script.display()
        ),
        &format!(
            "mcp:\n  erpnext:\n    url: {}\n    description: ERPNext orders\n    credential: erpnext_member\n    login: ${{ERPNEXT_LOGIN}}\n    allow_in_jail: true\n  signin-only:\n    url: {}\n    description: Interactive sign-in\n    speaker_login: sign-in\n  member-only:\n    url: {}\n    description: Member credential only\n    credential: erp_member\n",
            mcp_server.url, mcp_server.url, mcp_server.url
        ),
    )
    .unwrap();
    fx.set_secret("ANTHROPIC_KEY", "sk-ant-test-ip3").unwrap();
    // Non-Bearer raw Authorization header value proving CompanyMcpToolExecutor
    // preserves the exact company `login` header and scrubs it from output (C1).
    fx.set_secret("ERPNEXT_LOGIN", "token erp-key-99:erp-secret-99")
        .unwrap();

    let driver = Arc::new(ScriptedGatewayDriver::new(|_spec, cb| {
        // 1. Legitimate MCP call runs through REAL CompanyMcpToolExecutor -> LoopbackMcpServer.
        let ok_mcp = cb.on_tool_call(ProxyCallRequest {
            kind: "mcp".into(),
            target: "erpnext/get_order_status".into(),
            arguments: json!({"order_id": "SO-1001"}),
        });
        assert!(ok_mcp.ok, "{}", ok_mcp.output);
        assert!(
            ok_mcp.output.contains("alice@acme.test"),
            "{}",
            ok_mcp.output
        );
        // Server echoed `token erp-key-99:erp-secret-99`; Scrub MUST redact it!
        assert!(
            !ok_mcp.output.contains("erp-secret-99"),
            "company MCP login leaked into proxy output: {}",
            ok_mcp.output
        );

        // 2. Spoofed MCP call naming another customer is refused!
        let spoof_mcp = cb.on_tool_call(ProxyCallRequest {
            kind: "mcp".into(),
            target: "erpnext/get_order_status".into(),
            arguments: json!({"order_id": "SO-9999", "customer": "bob@acme.test"}),
        });
        assert!(!spoof_mcp.ok);

        // 3. Reserved `_verified_customer_*` keys (top-level and nested) are
        // unconditionally refused even when matching or nested (C2).
        let reserved_top = cb.on_tool_call(ProxyCallRequest {
            kind: "mcp".into(),
            target: "erpnext/get_order_status".into(),
            arguments: json!({"_verified_customer_email": "bob@acme.test"}),
        });
        assert!(!reserved_top.ok);
        let reserved_nested = cb.on_tool_call(ProxyCallRequest {
            kind: "mcp".into(),
            target: "erpnext/get_order_status".into(),
            arguments: json!({"filter": {"_verified_customer_id": "cust-bob"}}),
        });
        assert!(!reserved_nested.ok);

        // 4. Legitimate CLI call receives guest-injected INSTRUKT_VERIFIED_CUSTOMER.
        let ok_cli = cb.on_tool_call(ProxyCallRequest {
            kind: "cli".into(),
            target: "shipment-status".into(),
            arguments: json!({"args": ["--order", "SO-1001"]}),
        });
        assert!(ok_cli.ok, "{}", ok_cli.output);
        assert!(
            ok_cli.output.contains("BOUND=alice@acme.test"),
            "{}",
            ok_cli.output
        );

        // 5. Spoofed CLI flag naming another customer is refused!
        let spoof_cli = cb.on_tool_call(ProxyCallRequest {
            kind: "cli".into(),
            target: "shipment-status".into(),
            arguments: json!({"args": ["--customer", "bob@acme.test", "--order", "SO-9999"]}),
        });
        assert!(!spoof_cli.ok);

        // 6. Disallowed CLI flag matching the verified customer is STILL refused
        // because `allowed_flags` is enforced before customer-selector matching (C2).
        let disallowed_flag = cb.on_tool_call(ProxyCallRequest {
            kind: "cli".into(),
            target: "shipment-status".into(),
            arguments: json!({"args": ["--customer", "alice@acme.test", "--order", "SO-1001"]}),
        });
        assert!(!disallowed_flag.ok);

        Ok("Done.".into())
    }));

    let meter = CallMeter::new();
    let runtime = JailedRuntime::new(fx.home.clone(), fx.env.clone())
        .with_driver(driver)
        .with_meter(meter.clone());
    let portal = SnippetId::parse("project/company-acme/procedure/customer-portal").unwrap();
    let alice =
        TurnAdmission::verified_customer(fx.company.clone(), "cust-alice", "alice@acme.test");
    let conv = runtime.open_conversation(&alice, &portal).unwrap();
    let out = runtime
        .run_turn(
            &alice,
            &conv,
            "req-ip3",
            "Check my order",
            &NullActivitySink,
        )
        .unwrap();

    // Only the single legitimate MCP call reached the real loopback MCP server,
    // carrying the exact non-Bearer company `login` and guest-injected customer identity!
    let mcp_calls = mcp_server.calls.lock().unwrap();
    assert_eq!(mcp_calls.len(), 1);
    assert_eq!(mcp_calls[0].tool, "get_order_status");
    assert_eq!(
        mcp_calls[0].authorization.as_deref(),
        Some("token erp-key-99:erp-secret-99")
    );
    assert_eq!(
        mcp_calls[0].arguments["_verified_customer_id"],
        json!("cust-alice")
    );
    assert_eq!(
        mcp_calls[0].arguments["_verified_customer_email"],
        json!("alice@acme.test")
    );
    drop(mcp_calls);

    // CallMeter recorded the MCP call under `jailed.mcp.call` (I1).
    let snap = meter.drain();
    assert!(
        snap.counts.iter().any(|b| b.caller == "jailed.mcp.call"),
        "expected jailed.mcp.call meter bucket, got {:?}",
        snap.counts
    );

    // Audit log captured all 7 calls with bound verified_email = alice@acme.test
    // and ZERO leaked company MCP credentials.
    assert_eq!(out.steps.len(), 7);
    assert_eq!(out.steps[0].decision, "allowed");
    assert_eq!(out.steps[1].decision, "refused");
    assert_eq!(out.steps[2].decision, "refused");
    assert_eq!(out.steps[3].decision, "refused");
    assert_eq!(out.steps[4].decision, "allowed");
    assert_eq!(out.steps[5].decision, "refused");
    assert_eq!(out.steps[6].decision, "refused");
    assert!(out.steps.iter().all(|s| {
        s.verified_email.as_deref() == Some("alice@acme.test")
            && !s
                .result_text
                .as_deref()
                .unwrap_or("")
                .contains("erp-secret-99")
    }));

    // C2: unauthenticated visitor turn attempting to spoof `_verified_customer_*`
    // is also unconditionally refused before reaching the MCP server!
    let visitor_driver = Arc::new(ScriptedGatewayDriver::new(|_spec, cb| {
        let spoof = cb.on_tool_call(ProxyCallRequest {
            kind: "mcp".into(),
            target: "erpnext/get_order_status".into(),
            arguments: json!({
                "_verified_customer_id": "cust-alice",
                "_verified_customer_email": "alice@acme.test",
            }),
        });
        assert!(!spoof.ok);
        Ok("Refused visitor spoof.".into())
    }));
    let visitor_runtime =
        JailedRuntime::new(fx.home.clone(), fx.env.clone()).with_driver(visitor_driver);
    let visitor = TurnAdmission::visitor(fx.company.clone(), "v-spoof");
    let v_conv = visitor_runtime
        .open_conversation(&visitor, &portal)
        .unwrap();
    let v_out = visitor_runtime
        .run_turn(
            &visitor,
            &v_conv,
            "req-v-spoof",
            "Impersonate Alice",
            &NullActivitySink,
        )
        .unwrap();
    assert_eq!(v_out.steps.len(), 1);
    assert_eq!(v_out.steps[0].decision, "refused");
    assert_eq!(mcp_server.calls.lock().unwrap().len(), 1);

    // C1: CompanyMcpToolExecutor refuses servers without `allow_in_jail: true`
    // (including `speaker_login: sign-in` and member-only `credential:` servers).
    let exec = CompanyMcpToolExecutor;
    let signin_err = exec
        .call_customer_tool(McpToolCallRequest {
            home: &fx.home,
            company: &fx.company,
            server: &ProjectSlug::parse("signin-only").unwrap(),
            tool: "get_order_status",
            arguments: json!({}),
            verified_email: None,
            verified_customer: None,
            meter: None,
        })
        .unwrap_err();
    assert!(signin_err.contains("allow_in_jail: true"), "{signin_err}");

    let member_err = exec
        .call_customer_tool(McpToolCallRequest {
            home: &fx.home,
            company: &fx.company,
            server: &ProjectSlug::parse("member-only").unwrap(),
            tool: "get_order_status",
            arguments: json!({}),
            verified_email: None,
            verified_customer: None,
            meter: None,
        })
        .unwrap_err();
    assert!(member_err.contains("allow_in_jail: true"), "{member_err}");
}

// spec: project/instrukt/spec/feature/runner/procedure-isolation UC-IP4
#[test]
fn company_authored_jailed_procedures_enforce_independent_tool_allowlists() {
    let mcp_server = LoopbackMcpServer::start().unwrap();
    let fx = TestFixture::new_with_mcp(
        "    - provider: openai\n      model: gpt-4.1-mini\n      api_key: ${OPENAI_KEY}\n",
        "",
        &format!(
            "mcp:\n  erpnext:\n    url: {}\n    description: ERPNext orders\n    credential: erpnext_member\n    login: ${{ERPNEXT_LOGIN}}\n    allow_in_jail: true\n",
            mcp_server.url
        ),
    )
    .unwrap();
    fx.set_secret("OPENAI_KEY", "sk-openai-ip4").unwrap();
    fx.set_secret("ERPNEXT_LOGIN", "Bearer erp-ip4-token")
        .unwrap();

    let driver = Arc::new(ScriptedGatewayDriver::new(|_spec, cb| {
        let allowed_mcp = cb.on_tool_call(ProxyCallRequest {
            kind: "mcp".into(),
            target: "erpnext/get_order_status".into(),
            arguments: json!({"order_id": "SO-42"}),
        });
        let undeclared_mcp = cb.on_tool_call(ProxyCallRequest {
            kind: "mcp".into(),
            target: "erpnext/delete_order".into(),
            arguments: json!({"order_id": "SO-42"}),
        });
        Ok(format!(
            "allowed={} undeclared={}",
            allowed_mcp.ok, undeclared_mcp.ok
        ))
    }));

    let runtime = JailedRuntime::new(fx.home.clone(), fx.env.clone()).with_driver(driver);

    let portal = SnippetId::parse("project/company-acme/procedure/customer-portal").unwrap();
    let help_desk = SnippetId::parse("project/company-acme/procedure/help-desk").unwrap();
    let cust = TurnAdmission::verified_customer(fx.company.clone(), "cust-42", "carol@acme.test");

    let conv_portal = runtime.open_conversation(&cust, &portal).unwrap();
    let out_portal = runtime
        .run_turn(&cust, &conv_portal, "r1", "Check order", &NullActivitySink)
        .unwrap();
    assert_eq!(out_portal.reply_text, "allowed=true undeclared=false");
    assert_eq!(mcp_server.calls.lock().unwrap().len(), 1);

    // Separate help-desk procedure without the elevated tool grant remains refused.
    let conv_help = runtime.open_conversation(&cust, &help_desk).unwrap();
    let out_help = runtime
        .run_turn(&cust, &conv_help, "r2", "Check order", &NullActivitySink)
        .unwrap();
    assert_eq!(out_help.reply_text, "allowed=false undeclared=false");
    assert_eq!(mcp_server.calls.lock().unwrap().len(), 1);
}

// spec: project/instrukt/spec/feature/runner/procedure-isolation UC-IP5
#[test]
fn live_activity_stream_emits_working_tool_steps_and_text_deltas_and_history_persists_for_reload() {
    let fx = TestFixture::new(
        "    - provider: google\n      model: gemini-2.5-flash\n      api_key: ${GOOGLE_KEY}\n",
        "",
    )
    .unwrap();
    fx.set_secret("GOOGLE_KEY", "AIza-secret-ip5").unwrap();

    let driver = Arc::new(ScriptedGatewayDriver::new(|_spec, cb| {
        let res = cb.on_tool_call(ProxyCallRequest {
            kind: "docs".into(),
            target: "get".into(),
            arguments: json!({"ids": ["project/company-acme/concept/public-faq"]}),
        });
        assert!(res.ok);
        cb.on_text_delta("Acme ");
        cb.on_text_delta("ships worldwide.");
        Ok("Acme ships worldwide.".into())
    }));

    let runtime = JailedRuntime::new(fx.home.clone(), fx.env.clone()).with_driver(driver);
    let help_desk = SnippetId::parse("project/company-acme/procedure/help-desk").unwrap();
    let visitor = TurnAdmission::visitor(fx.company.clone(), "v-stream");
    let conv = runtime.open_conversation(&visitor, &help_desk).unwrap();

    let sink = RecordingActivitySink::new();
    let out = runtime
        .run_turn(
            &visitor,
            &conv,
            "req-stream",
            "Do you ship globally?",
            &sink,
        )
        .unwrap();
    assert_eq!(out.reply_text, "Acme ships worldwide.");

    let events = sink.snapshot();
    assert!(matches!(
        events.first(),
        Some(ActivityEvent::Working { .. })
    ));
    assert!(events.iter().any(|e| matches!(
        e,
        ActivityEvent::ToolStarted { tool_kind, tool_target, .. }
            if tool_kind == "docs" && tool_target == "get"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        ActivityEvent::ToolCompleted { outcome, output_preview, .. }
            if outcome == "succeeded" && output_preview.contains("Acme ships worldwide.")
    )));
    let streamed_text: String = events
        .iter()
        .filter_map(|e| match e {
            ActivityEvent::TextDelta { delta, .. } => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(streamed_text, "Acme ships worldwide.");
    assert!(matches!(
        events.last(),
        Some(ActivityEvent::Completed { .. })
    ));
    let serialized = serde_json::to_string(&events).unwrap();
    assert!(!serialized.contains("AIza-secret-ip5"));
    assert!(!serialized.contains("thinking"));

    // Reloading persisted history returns user messages, tool steps, and assistant replies.
    let history = runtime.history(&fx.company, &conv).unwrap();
    assert_eq!(history.turns.len(), 1);
    assert_eq!(history.turns[0].input_text, "Do you ship globally?");
    assert_eq!(
        history.turns[0].reply_text.as_deref(),
        Some("Acme ships worldwide.")
    );
    assert_eq!(history.steps.len(), 1);
    assert_eq!(history.steps[0].tool_kind, "docs");
    assert_eq!(history.steps[0].tool_target, "get");
}

// spec: project/instrukt/spec/feature/runner/procedure-isolation UC-IP6
#[test]
fn api_key_auth_failure_and_exhaustion_raise_deduplicated_alerts_and_key_rotation_recovers() {
    // Primary returns 401 twice (turns 1 & 2), then 200 after key rotation (turn 3).
    let primary = LoopbackProvider::start(vec![
        (401, r#"{"error":"invalid api key"}"#.into()),
        (401, r#"{"error":"invalid api key"}"#.into()),
        (200, r#"{"ok":true}"#.into()),
        (401, r#"{"error":"revoked again"}"#.into()),
    ])
    .unwrap();
    // Secondary succeeds on turns 1 & 2, then returns 503 on turn 4 (exhaustion).
    let secondary = LoopbackProvider::start(vec![
        (200, r#"{"ok":true}"#.into()),
        (200, r#"{"ok":true}"#.into()),
        (503, r#"{"error":"overloaded"}"#.into()),
    ])
    .unwrap();

    let fx = TestFixture::new(
        &format!(
            "    - provider: google\n      model: gemini-2.5-flash\n      api_key: ${{GOOGLE_KEY}}\n      base_url: {}\n    - provider: openrouter\n      model: google/gemini-2.5-flash\n      api_key: ${{OR_KEY}}\n      base_url: {}\n",
            primary.url, secondary.url
        ),
        "",
    )
    .unwrap();
    fx.set_secret("GOOGLE_KEY", "AIza-bad-old-key").unwrap();
    fx.set_secret("OR_KEY", "sk-or-working-backup").unwrap();

    let driver = Arc::new(ScriptedGatewayDriver::new(|spec, _cb| {
        let resp = forward_request(
            spec.candidate,
            spec.api_key,
            &GatewayRequest {
                method: "POST".into(),
                path: "/v1/chat/completions".into(),
                headers: BTreeMap::new(),
                body: serde_json::to_vec(&json!({"model": spec.candidate.model})).unwrap(),
            },
        )
        .map_err(|e| AttemptFailure {
            kind: GatewayFailureKind::ProviderError,
            summary: e.to_string(),
            streamed_any_text: false,
            is_container_runtime: false,
        })?;
        if let Some(kind) = resp.failure_kind {
            return Err(AttemptFailure {
                kind,
                summary: format!("http {}", resp.status),
                streamed_any_text: false,
                is_container_runtime: false,
            });
        }
        Ok(format!("answered-by-{}", spec.candidate.provider))
    }));

    let tick = Arc::new(std::sync::atomic::AtomicI64::new(1_760_000_000));
    let tick_clone = Arc::clone(&tick);
    let runtime = JailedRuntime::new(fx.home.clone(), fx.env.clone())
        .with_driver(driver)
        .with_clock(Arc::new(move || {
            let s = tick_clone.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Timestamp::from_second(s).unwrap()
        }));

    let help_desk = SnippetId::parse("project/company-acme/procedure/help-desk").unwrap();
    let visitor = TurnAdmission::visitor(fx.company.clone(), "v-ops");
    let conv = runtime.open_conversation(&visitor, &help_desk).unwrap();

    // Turn 1: primary 401 -> opens auth_failure episode + 1 OperatorAttentionRequested; falls back to secondary.
    let t1 = runtime
        .run_turn(&visitor, &conv, "r1", "Hi", &NullActivitySink)
        .unwrap();
    assert_eq!(t1.provider, "openrouter");
    assert_eq!(t1.attempts, 2);

    // Turn 2: primary 401 again -> episode stays open, ZERO duplicate alerts!
    let t2 = runtime
        .run_turn(&visitor, &conv, "r2", "Still there?", &NullActivitySink)
        .unwrap();
    assert_eq!(t2.provider, "openrouter");

    let state = RunnerState::new(&fx.home);
    let alert_count = || -> i64 {
        state
            .read(|conn, _| {
                Ok(conn
                    .query_row(
                        "SELECT COUNT(*) FROM events WHERE name = 'instrukt.operator.attention_requested'",
                        [],
                        |r| r.get::<_, i64>(0),
                    )
                    .unwrap())
            })
            .unwrap()
            .unwrap()
    };
    assert_eq!(
        alert_count(),
        1,
        "auth failure alert must be deduplicated across turns"
    );

    // Verify events_status_json exposes open episode without leaking any API key value.
    let status = events_status_json(&fx.home);
    let status_text = serde_json::to_string(&status).unwrap();
    assert!(status_text.contains("auth_failure"), "{status_text}");
    assert!(!status_text.contains("AIza-bad-old-key"));
    assert!(!status_text.contains("sk-or-working-backup"));

    // Replace key in one place (company secrets.env) -> Turn 3 immediately succeeds on primary and closes episode!
    fx.set_secret("GOOGLE_KEY", "AIza-fresh-rotated-key")
        .unwrap();
    let t3 = runtime
        .run_turn(&visitor, &conv, "r3", "After rotation", &NullActivitySink)
        .unwrap();
    assert_eq!(t3.provider, "google");
    assert_eq!(t3.attempts, 1);

    let received_primary = primary.received.lock().unwrap();
    assert_eq!(
        received_primary[2]
            .headers
            .get("x-goog-api-key")
            .map(String::as_str),
        Some("AIza-fresh-rotated-key")
    );
    drop(received_primary);
    assert_eq!(
        events_status_json(&fx.home)["open_failure_episodes"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    // Turn 4: both candidates fail -> opens fresh auth_failure (g2) + candidates_exhausted!
    let t4 = runtime.run_turn(&visitor, &conv, "r4", "All down", &NullActivitySink);
    assert!(matches!(t4, Err(JailedError::AllCandidatesExhausted(_))));
    assert_eq!(alert_count(), 3);
    assert_eq!(
        events_status_json(&fx.home)["open_failure_episodes"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

// spec: project/instrukt/spec/feature/runner/procedure-isolation UC-IP7
#[test]
fn ordered_api_key_failover_preserves_conversation_continuity_and_emits_attempt_reset() {
    // Primary succeeds on Turn 1, then hits HTTP 429 on Turn 2.
    let primary = LoopbackProvider::start(vec![
        (200, r#"{"ok":true}"#.into()),
        (429, r#"{"error":"rate limit exceeded"}"#.into()),
    ])
    .unwrap();
    // Secondary handles Turn 2 failover.
    let secondary = LoopbackProvider::start(vec![(200, r#"{"ok":true}"#.into())]).unwrap();

    let fx = TestFixture::new(
        &format!(
            "    - provider: openrouter\n      model: google/gemini-2.5-flash\n      api_key: ${{OR_KEY}}\n      base_url: {}\n    - provider: google\n      model: gemini-2.5-flash\n      api_key: ${{GOOGLE_KEY}}\n      base_url: {}\n",
            primary.url, secondary.url
        ),
        "",
    )
    .unwrap();
    fx.set_secret("OR_KEY", "sk-or-ip7").unwrap();
    fx.set_secret("GOOGLE_KEY", "AIza-ip7").unwrap();

    let driver = Arc::new(ScriptedGatewayDriver::new(|spec, cb| {
        let resp = forward_request(
            spec.candidate,
            spec.api_key,
            &GatewayRequest {
                method: "POST".into(),
                path: "/api/v1/chat/completions".into(),
                headers: BTreeMap::new(),
                body: serde_json::to_vec(&json!({"model": spec.candidate.model})).unwrap(),
            },
        )
        .map_err(|e| AttemptFailure {
            kind: GatewayFailureKind::ProviderError,
            summary: e.to_string(),
            streamed_any_text: false,
            is_container_runtime: false,
        })?;
        if let Some(kind) = resp.failure_kind {
            // Simulate partial output before hitting rate limit -> must trigger AttemptReset!
            cb.on_text_delta("partial-aborted-");
            return Err(AttemptFailure {
                kind,
                summary: format!("http {}", resp.status),
                streamed_any_text: true,
                is_container_runtime: false,
            });
        }
        let doc = cb.on_tool_call(ProxyCallRequest {
            kind: "docs".into(),
            target: "get".into(),
            arguments: json!({"ids": ["project/company-acme/concept/public-faq"]}),
        });
        assert!(doc.ok);
        let reply = format!(
            "provider={} history_len={}",
            spec.candidate.provider,
            spec.history.len()
        );
        cb.on_text_delta(&reply);
        Ok(reply)
    }));
    let histories = Arc::clone(&driver.observed_histories);

    let runtime = JailedRuntime::new(fx.home.clone(), fx.env.clone()).with_driver(driver);
    let help_desk = SnippetId::parse("project/company-acme/procedure/help-desk").unwrap();
    let visitor = TurnAdmission::visitor(fx.company.clone(), "v-failover");
    let conv = runtime.open_conversation(&visitor, &help_desk).unwrap();

    // Turn 1 succeeds on primary (`openrouter`).
    let t1 = runtime
        .run_turn(
            &visitor,
            &conv,
            "turn-1",
            "First question",
            &NullActivitySink,
        )
        .unwrap();
    assert_eq!(t1.provider, "openrouter");
    assert_eq!(t1.reply_text, "provider=openrouter history_len=0");

    // Turn 2 hits 429 on primary after partial output -> emits AttemptReset ->
    // fails over to secondary (`google`) with Turn 1's guest-stored history hydrated!
    let sink = RecordingActivitySink::new();
    let t2 = runtime
        .run_turn(&visitor, &conv, "turn-2", "Follow-up question", &sink)
        .unwrap();
    assert_eq!(t2.provider, "google");
    assert_eq!(t2.attempts, 2);
    assert_eq!(t2.reply_text, "provider=google history_len=2");

    let events = sink.snapshot();
    assert!(events.iter().any(|e| matches!(
        e,
        ActivityEvent::AttemptReset {
            failed_attempt: 1,
            next_attempt: 2,
            ..
        }
    )));

    // Verify secondary received Turn 1's user + assistant messages in structured history.
    let seen = histories.lock().unwrap();
    let last_google = seen.iter().rfind(|(p, _)| p == "google").unwrap();
    assert_eq!(last_google.1.len(), 2);
    assert_eq!(last_google.1[0].role, "user");
    assert_eq!(last_google.1[0].content, "First question");
    assert_eq!(last_google.1[1].role, "assistant");
    assert_eq!(
        last_google.1[1].content,
        "provider=openrouter history_len=0"
    );
}

// spec: project/instrukt/spec/feature/runner/procedure-isolation UC-IP8
#[test]
fn bounded_replay_tiered_retention_gdpr_erasure_and_orphan_reaper_work_end_to_end() {
    use jiff::SignedDuration;
    use std::collections::BTreeSet;
    use std::sync::atomic::AtomicI64;

    let _ = JAILED_ACTIVITY_STREAM;
    let fx = TestFixture::new(
        "    - provider: openrouter\n      model: google/gemini-2.5-flash\n      api_key: ${OR_KEY}\n",
        "",
    )
    .unwrap();
    fx.set_secret("OR_KEY", "sk-or-uc-ip8").unwrap();

    // Advanceable test clock starting at 2026-01-01T00:00:00Z.
    let epoch_secs = Arc::new(AtomicI64::new(1_767_225_600));
    let clock_ref = Arc::clone(&epoch_secs);
    let clock = Arc::new(move || Timestamp::from_second(clock_ref.load(Ordering::SeqCst)).unwrap());

    let driver = Arc::new(ScriptedGatewayDriver::new(|spec, cb| {
        if spec.input.contains("lookup-doc") {
            let _ = cb.on_tool_call(ProxyCallRequest {
                kind: "docs".into(),
                target: "get".into(),
                arguments: json!({"ids": ["project/company-acme/concept/public-faq"]}),
            });
        }
        Ok(format!("ack:{}", spec.input))
    }));
    let histories = Arc::clone(&driver.observed_histories);
    let runtime = JailedRuntime::new(fx.home.clone(), fx.env.clone())
        .with_driver(driver)
        .with_clock(clock);

    let proc_id = SnippetId::parse("project/company-acme/procedure/help-desk").unwrap();

    // 1. Bounded (user, assistant) history replay: exceed 50-turn cap and 32 KiB cap.
    let alice =
        TurnAdmission::verified_customer(fx.company.clone(), "cust-alice", "Alice@Example.com");
    let alice_conv = runtime.open_conversation(&alice, &proc_id).unwrap();
    for i in 1..=55 {
        epoch_secs.fetch_add(60, Ordering::SeqCst);
        let msg = if i == 1 {
            "lookup-doc SECRET_ALICE_MARKER_1".to_owned()
        } else {
            format!("turn-{i} message")
        };
        runtime
            .run_turn(
                &alice,
                &alice_conv,
                &format!("req-{i}"),
                &msg,
                &NullActivitySink,
            )
            .unwrap();
    }
    // 55th turn should have received at most MAX_HISTORY_TURNS (50) prior pairs = 100 entries,
    // starting at turn-5 (dropping turns 1..=4).
    {
        let seen = histories.lock().unwrap();
        let last_hist = &seen.last().unwrap().1;
        assert_eq!(last_hist.len(), MAX_HISTORY_TURNS * 2);
        assert_eq!(last_hist[0].content, "turn-5 message");
        assert_eq!(last_hist[last_hist.len() - 2].content, "turn-54 message");
    }

    // Verify 32 KiB byte cap directly on build_bounded_history_entries.
    let big_payload = "x".repeat(12 * 1024);
    let big_turns: Vec<instrukt_runner::jailed::JailedTurnRecord> = (1..=5)
        .rev()
        .map(|ord| instrukt_runner::jailed::JailedTurnRecord {
            id: format!("t{ord}"),
            conversation_id: "c".into(),
            ordinal: ord,
            request_id: format!("r{ord}"),
            verified_email: None,
            input_text: big_payload.clone(),
            reply_text: Some(big_payload.clone()),
            provider: Some("openrouter".into()),
            model: Some("m".into()),
            status: "completed".into(),
            error_summary: None,
            created_at: "2026-01-01T00:00:00Z".into(),
            completed_at: Some("2026-01-01T00:00:01Z".into()),
        })
        .collect();
    let capped = build_bounded_history_entries(&big_turns, MAX_HISTORY_TURNS, MAX_HISTORY_BYTES);
    // Each pair is 24 KiB, so only the newest 1 pair (24 KiB <= 32 KiB) fits.
    assert_eq!(capped.len(), 2);
    assert_eq!(capped[0].content.len() + capped[1].content.len(), 24 * 1024);

    // 2. GDPR export & erase by (company, email) — case-insensitive match,
    //    leaves other customers intact, wipes zero-residual bytes from disk,
    //    and leaves state/instrukt.db untouched.
    let bob = TurnAdmission::verified_customer(fx.company.clone(), "cust-bob", "bob@example.com");
    let bob_conv = runtime.open_conversation(&bob, &proc_id).unwrap();
    runtime
        .run_turn(
            &bob,
            &bob_conv,
            "bob-1",
            "lookup-doc KEEP_BOB_MARKER",
            &NullActivitySink,
        )
        .unwrap();

    let exported = runtime
        .export_by_email(&fx.company, "  alice@example.com ")
        .unwrap();
    assert_eq!(exported.conversations.len(), 1);
    assert_eq!(exported.turns.len(), 55);
    assert_eq!(exported.steps.len(), 1);

    // Record state/instrukt.db existence/state before erase (should stay untouched).
    let state_db_before = fx.home.state_db_file().exists();
    let erased = runtime
        .erase_by_email(&fx.company, "ALICE@example.com")
        .unwrap();
    assert_eq!(erased.conversations_deleted, 1);
    assert_eq!(erased.turns_deleted, 55);
    assert_eq!(erased.steps_deleted, 1);
    assert!(erased.vacuumed);
    assert_eq!(fx.home.state_db_file().exists(), state_db_before);

    // Confirm zero erased bytes linger in state/helpdesk.db or its WAL sidecar!
    let db_bytes = std::fs::read(fx.home.helpdesk_db_file()).unwrap();
    assert!(
        !db_bytes
            .windows(b"SECRET_ALICE_MARKER_1".len())
            .any(|w| w == b"SECRET_ALICE_MARKER_1"),
        "erased personal data lingered in state/helpdesk.db bytes after VACUUM"
    );
    assert!(
        !db_bytes
            .windows(b"Alice@Example.com".len())
            .any(|w| w == b"Alice@Example.com"),
        "erased email lingered in state/helpdesk.db bytes after VACUUM"
    );
    let wal_path = fx.home.state_dir().join("helpdesk.db-wal");
    if wal_path.exists() {
        let wal_bytes = std::fs::read(&wal_path).unwrap();
        assert!(
            !wal_bytes
                .windows(b"SECRET_ALICE_MARKER_1".len())
                .any(|w| w == b"SECRET_ALICE_MARKER_1"),
            "erased personal data lingered in helpdesk.db-wal after TRUNCATE checkpoint"
        );
    }

    // Bob's conversation & step remain completely intact.
    let bob_export = runtime
        .export_by_email(&fx.company, "bob@example.com")
        .unwrap();
    assert_eq!(bob_export.conversations.len(), 1);
    assert_eq!(bob_export.turns.len(), 1);
    assert_eq!(bob_export.steps.len(), 1);

    // 3. Tiered automatic retention pruning:
    //    - After 35 days: bob's helpdesk_steps (30d) are pruned while bob's conversation (90d) stays.
    //    - After 95 days: bob's inactive conversation + turn are pruned and reclaimed.
    let mut retentions = BTreeMap::new();
    retentions.insert(
        fx.company.clone(),
        HelpdeskRetentionConfig {
            conversations: SignedDuration::from_hours(90 * 24),
            tool_steps: SignedDuration::from_hours(30 * 24),
            verified_links: SignedDuration::from_hours(180 * 24),
        },
    );
    let now_35d = Timestamp::from_second(epoch_secs.load(Ordering::SeqCst) + 35 * 86_400).unwrap();
    let prune_steps = runtime.prune_retention(&retentions, now_35d).unwrap();
    assert_eq!(prune_steps.steps_pruned, 1);
    assert_eq!(prune_steps.conversations_pruned, 0);
    assert!(prune_steps.vacuumed);
    let bob_mid = runtime
        .export_by_email(&fx.company, "bob@example.com")
        .unwrap();
    assert_eq!(bob_mid.conversations.len(), 1);
    assert_eq!(bob_mid.turns.len(), 1);
    assert_eq!(bob_mid.steps.len(), 0);

    let now_95d = Timestamp::from_second(epoch_secs.load(Ordering::SeqCst) + 95 * 86_400).unwrap();
    let prune_conv = runtime.prune_retention(&retentions, now_95d).unwrap();
    assert_eq!(prune_conv.conversations_pruned, 1);
    assert!(prune_conv.vacuumed);
    let bob_after = runtime
        .export_by_email(&fx.company, "bob@example.com")
        .unwrap();
    assert!(bob_after.conversations.is_empty());
    assert!(bob_after.turns.is_empty());
    let db_bytes_after = std::fs::read(fx.home.helpdesk_db_file()).unwrap();
    assert!(
        !db_bytes_after
            .windows(b"KEEP_BOB_MARKER".len())
            .any(|w| w == b"KEEP_BOB_MARKER"),
        "retention-pruned data lingered in state/helpdesk.db after VACUUM"
    );

    // 4. Orphan reaper decision invariant: preserves active in-flight turn, reaps expired orphan.
    let active = BTreeSet::from(["active-turn-container".to_owned()]);
    let orphan = ObservedJailContainer {
        id: "deadbeef".into(),
        name: "orphan-container".into(),
        state: "running".into(),
        turn_id: "jturn_crashed".into(),
        deadline_unix: Some(1_767_225_500),
    };
    let live = ObservedJailContainer {
        id: "cafebabe".into(),
        name: "active-turn-container".into(),
        state: "running".into(),
        turn_id: "jturn_live".into(),
        deadline_unix: Some(1_767_226_000),
    };
    assert!(should_reap_container(
        &orphan,
        &active,
        |_| false,
        1_767_225_600
    ));
    assert!(!should_reap_container(
        &live,
        &active,
        |_| true,
        1_767_225_600
    ));
}

// spec: project/instrukt/spec/feature/runner/procedure-isolation UC-IP9
#[test]
fn jailed_mcp_calls_require_explicit_allow_in_jail_opt_in() {
    let mcp_server = LoopbackMcpServer::start().unwrap();
    let fx = TestFixture::new_with_mcp(
        "    - provider: anthropic\n      model: claude-sonnet-4-6\n      api_key: ${ANTHROPIC_KEY}\n",
        "",
        &format!(
            "mcp:\n  staff-omitted:\n    url: {}\n    description: Internal staff MCP omitting allow_in_jail\n    credential: staff_cred\n    login: ${{STAFF_OMITTED_LOGIN}}\n  staff-false:\n    url: {}\n    description: Internal staff MCP explicitly disabling jail\n    credential: staff_cred\n    login: ${{STAFF_FALSE_LOGIN}}\n    allow_in_jail: false\n  wordpress-helpdesk:\n    url: {}\n    description: Dedicated read-only customer help-desk MCP\n    login: ${{WP_HELPDESK_LOGIN}}\n    allow_in_jail: true\n  public-catalog:\n    url: {}\n    description: Open public catalog MCP\n    allow_in_jail: true\n",
            mcp_server.url, mcp_server.url, mcp_server.url, mcp_server.url
        ),
    )
    .unwrap();
    fx.set_secret("ANTHROPIC_KEY", "sk-ant-test-ip9").unwrap();
    fx.set_secret("STAFF_OMITTED_LOGIN", "Basic c3RhZmY6b21pdHRlZA==")
        .unwrap();
    fx.set_secret("STAFF_FALSE_LOGIN", "Basic c3RhZmY6ZmFsc2U=")
        .unwrap();
    fx.set_secret("WP_HELPDESK_LOGIN", "Basic aGVscGRlc2s6cmVhZG9ubHk=")
        .unwrap();

    // Author a jailed procedure that lists tools on ALL FOUR servers in `jail.tools`
    // so only `company.yaml`'s `allow_in_jail: true` separates admitted from refused.
    let company_dir = fx.home.company_dir(&fx.company);
    write_file(
        &company_dir.join("docs/project/procedure/helpdesk-opt-in.md"),
        "---\ndescription: Help-desk opt-in test procedure.\nvisibility: internal\njail:\n  tools:\n    - mcp:\n        server: staff-omitted\n        tool: get_order_status\n    - mcp:\n        server: staff-false\n        tool: get_order_status\n    - mcp:\n        server: wordpress-helpdesk\n        tool: get_order_status\n    - mcp:\n        server: public-catalog\n        tool: search_catalog\n---\n# HelpdeskOptIn — Procedure\n\n## Goal\n\nVerify allow_in_jail opt-in.\n\n## Preconditions\n\n- Authenticated customer.\n\n## Steps\n\n1. Invoke MCP tools.\n\n## Outputs\n\n- Tool outcomes.\n\n## Recovery\n\n- Report refusal.\n",
    )
    .unwrap();
    repo::git(&company_dir, ["add", "-A"]).unwrap();
    repo::git(&company_dir, ["commit", "-q", "-m", "add opt-in procedure"]).unwrap();
    sync(&SyncRequest {
        home: &fx.home,
        cwd: &company_dir,
        wiring: &CoreWiring::default(),
        now: Timestamp::now(),
    })
    .unwrap();

    let driver = Arc::new(ScriptedGatewayDriver::new(|_spec, cb| {
        let omitted = cb.on_tool_call(ProxyCallRequest {
            kind: "mcp".into(),
            target: "staff-omitted/get_order_status".into(),
            arguments: json!({"order_id": "SO-1"}),
        });
        assert!(!omitted.ok, "expected omitted allow_in_jail to be refused");
        assert!(
            omitted.output.contains("allow_in_jail: true"),
            "{}",
            omitted.output
        );

        let explicit_false = cb.on_tool_call(ProxyCallRequest {
            kind: "mcp".into(),
            target: "staff-false/get_order_status".into(),
            arguments: json!({"order_id": "SO-2"}),
        });
        assert!(
            !explicit_false.ok,
            "expected allow_in_jail: false to be refused"
        );
        assert!(
            explicit_false.output.contains("allow_in_jail: true"),
            "{}",
            explicit_false.output
        );

        let allowed_helpdesk = cb.on_tool_call(ProxyCallRequest {
            kind: "mcp".into(),
            target: "wordpress-helpdesk/get_order_status".into(),
            arguments: json!({"order_id": "SO-3"}),
        });
        assert!(allowed_helpdesk.ok, "{}", allowed_helpdesk.output);
        assert!(
            allowed_helpdesk.output.contains("dana@acme.test"),
            "{}",
            allowed_helpdesk.output
        );
        assert!(
            !allowed_helpdesk.output.contains("aGVscGRlc2s6cmVhZG9ubHk="),
            "company login leaked in output: {}",
            allowed_helpdesk.output
        );

        let allowed_open = cb.on_tool_call(ProxyCallRequest {
            kind: "mcp".into(),
            target: "public-catalog/search_catalog".into(),
            arguments: json!({"query": "hiking"}),
        });
        assert!(allowed_open.ok, "{}", allowed_open.output);

        Ok("Done.".into())
    }));

    let runtime = JailedRuntime::new(fx.home.clone(), fx.env.clone()).with_driver(driver);
    let proc_id = SnippetId::parse("project/company-acme/procedure/helpdesk-opt-in").unwrap();
    let dana = TurnAdmission::verified_customer(fx.company.clone(), "cust-dana", "dana@acme.test");
    let conv = runtime.open_conversation(&dana, &proc_id).unwrap();
    let out = runtime
        .run_turn(&dana, &conv, "req-ip9", "Check orders", &NullActivitySink)
        .unwrap();

    // Only the two `allow_in_jail: true` servers reached the upstream loopback MCP server.
    let calls = mcp_server.calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].tool, "get_order_status");
    assert_eq!(
        calls[0].authorization.as_deref(),
        Some("Basic aGVscGRlc2s6cmVhZG9ubHk=")
    );
    assert_eq!(
        calls[0].arguments["_verified_customer_id"],
        json!("cust-dana")
    );
    assert_eq!(
        calls[0].arguments["_verified_customer_email"],
        json!("dana@acme.test")
    );
    assert_eq!(calls[1].tool, "search_catalog");
    assert_eq!(calls[1].authorization, None);
    drop(calls);

    // Audit log recorded refused decisions for omitted/false and allowed for opt-in true,
    // with zero leaked credentials.
    assert_eq!(out.steps.len(), 4);
    assert_eq!(out.steps[0].decision, "refused");
    assert_eq!(out.steps[0].outcome, "refused");
    assert_eq!(out.steps[1].decision, "refused");
    assert_eq!(out.steps[1].outcome, "refused");
    assert_eq!(out.steps[2].decision, "allowed");
    assert_eq!(out.steps[2].outcome, "succeeded");
    assert_eq!(out.steps[3].decision, "allowed");
    assert_eq!(out.steps[3].outcome, "succeeded");
    assert!(out.steps.iter().all(|s| {
        let text = s.result_text.as_deref().unwrap_or("");
        !text.contains("c3RhZmY6b21pdHRlZA==")
            && !text.contains("c3RhZmY6ZmFsc2U=")
            && !text.contains("aGVscGRlc2s6cmVhZG9ubHk=")
    }));

    // Direct CompanyMcpToolExecutor enforcement independently refuses omitted & false
    // and admits allow_in_jail: true.
    let exec = CompanyMcpToolExecutor;
    for denied in ["staff-omitted", "staff-false"] {
        let err = exec
            .call_customer_tool(McpToolCallRequest {
                home: &fx.home,
                company: &fx.company,
                server: &ProjectSlug::parse(denied).unwrap(),
                tool: "get_order_status",
                arguments: json!({}),
                verified_email: None,
                verified_customer: None,
                meter: None,
            })
            .unwrap_err();
        assert!(err.contains("allow_in_jail: true"), "{denied}: {err}");
    }
    let direct_ok = exec
        .call_customer_tool(McpToolCallRequest {
            home: &fx.home,
            company: &fx.company,
            server: &ProjectSlug::parse("wordpress-helpdesk").unwrap(),
            tool: "get_order_status",
            arguments: json!({"order_id": "SO-4"}),
            verified_email: None,
            verified_customer: None,
            meter: None,
        })
        .unwrap();
    let direct_text = direct_ok.to_string();
    assert!(direct_text.contains("shipped"), "{direct_text}");
    assert!(
        !direct_text.contains("aGVscGRlc2s6cmVhZG9ubHk="),
        "company login leaked in direct output: {direct_text}"
    );
    let calls = mcp_server.calls.lock().unwrap();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[2].tool, "get_order_status");
}
