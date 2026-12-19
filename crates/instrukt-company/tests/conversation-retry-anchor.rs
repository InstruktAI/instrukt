//! Focused crate integration test verifying that company conversation retry
//! scheduling samples `scheduled_at` strictly before committing the observable
//! `retry_count` increment in SQLite.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use instrukt_company::conversations::{
    AttemptStatus, FAILED_RETRY_DELAY, InboundConversationMessage, Ports,
};
use instrukt_connector::{
    Admission, AnswerError, AnswerReceipt, CapturedSource, Connector, ConnectorError,
    ContextSelector, Declaration, Declared, Inbox, Incoming, Kind, Limits, Place, SecretResolver,
    Sender,
};
use instrukt_core::config::{
    Admitted, COMPANY_DOCUMENT, COMPANY_SCHEMA_VERSION, Current, Env, GLOBAL_SCHEMA_VERSION,
    NativeCapabilities, RuntimeDeclaration, install_connector_declarations,
    install_runtime_declarations,
};
use instrukt_core::home::Home;
use instrukt_core::ids::{InputId, ProjectSlug, RunId};
use instrukt_core::state_db::StateDb;
use instrukt_runner::consumers::{KeyedDelivery, KeyedOutcome};
use instrukt_runner::interfaces::{CompanyPorts, CompanyStart, ConversationConsumerContext};
use instrukt_runner::runtime::{
    ObservedTurn, Presence, RuntimeAdapter, RuntimeRegistry, SessionState, Thread, ThreadLifecycle,
    TurnState,
};
use jiff::{SignedDuration, Timestamp};
use tokio::sync::{mpsc, watch};

static RUNTIME: RuntimeDeclaration = RuntimeDeclaration {
    name: "t3",
    purges_threads: true,
    worktree_create: true,
    worktree_attach: true,
    cold_text_source: true,
    link: false,
    notify: false,
    unattended_agent_selection: true,
    native_capabilities: NativeCapabilities {
        shared_delegation: true,
        worktree_attach: true,
        agent_selection: true,
    },
    turn_files: None,
    shipped_yaml: "",
    legacy_history_normalizer: None,
};
static RUNTIMES: [&RuntimeDeclaration; 1] = [&RUNTIME];

static SLACK_DECLARATION: Declaration = Declaration {
    key: "slack",
    transport: instrukt_connector::Transport::Connection,
    message_chars: 12_000,
    fields: &[],
    setup: "",
    manifest: None,
};
static CONNECTOR_DECLARATIONS: [&Declaration; 1] = [&SLACK_DECLARATION];

struct StubConnector;

#[async_trait]
impl Connector for StubConnector {
    fn limits(&self) -> Limits {
        Limits {
            message_chars: 12_000,
            working_refresh: None,
        }
    }

    async fn listen(
        &self,
        inbox: Arc<dyn Inbox>,
        mut shutdown: watch::Receiver<bool>,
    ) -> Result<(), ConnectorError> {
        inbox.connected();
        let _ = shutdown.wait_for(|requested| *requested).await;
        Ok(())
    }

    async fn admit(&self, _sender: &str) -> Admission {
        Admission::Admitted(Sender {
            name: "Ada".into(),
            email: None,
            is_admin: false,
        })
    }

    async fn capture(
        &self,
        _conversation: &str,
        _message: &str,
        text: &str,
        _context: instrukt_connector::RequestContext<'_>,
        _selector: &mut dyn ContextSelector,
    ) -> Result<CapturedSource, ConnectorError> {
        Ok(CapturedSource {
            display: None,
            fallback_label: None,
            text: text.to_owned(),
            selected_newest_first: Vec::new(),
            attachments: None,
        })
    }

    async fn answer(
        &self,
        _conversation: &str,
        _part: &str,
        _origin: Option<&instrukt_connector::PostOrigin>,
        _context: instrukt_connector::RequestContext<'_>,
    ) -> Result<AnswerReceipt, AnswerError> {
        Err(AnswerError {
            cause: "unused in reattached retry test".into(),
        })
    }

    async fn turn_away(
        &self,
        _conversation: &str,
        _text: &str,
        _context: instrukt_connector::RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        Ok(())
    }

    async fn unavailable_notice(
        &self,
        _conversation: &str,
        _member: &str,
        _text: &str,
        _context: instrukt_connector::RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        Ok(())
    }

    fn place(&self, conversation: &str, message: &str) -> Place {
        Place(conversation.to_owned(), message.to_owned())
    }

    async fn status(
        &self,
        _place: &Place,
        _text: Option<&str>,
        _context: instrukt_connector::RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        Ok(())
    }
}

struct StubKind;

#[async_trait::async_trait]
impl Kind for StubKind {
    fn declaration(&self) -> &'static Declaration {
        &SLACK_DECLARATION
    }

    fn open(
        &self,
        _company: &str,
        _connector: &str,
        _declared: &Declared,
        _secrets: &dyn SecretResolver,
    ) -> Result<Box<dyn Connector>, ConnectorError> {
        Ok(Box::new(StubConnector))
    }
}

fn build_stub_kind(
    _lookup: &dyn Fn(&str) -> Option<String>,
    _gate: instrukt_outside::Gate,
    _meter: instrukt_outside::CallMeter,
    _caller: &str,
    _mode: instrukt_connector::CallMode,
) -> Result<Box<dyn Kind>, ConnectorError> {
    Ok(Box::new(StubKind))
}

#[path = "support/index.rs"]
mod index;
#[path = "support/publisher.rs"]
mod publisher;
#[path = "support/runtime.rs"]
mod runtime;

use publisher::NoopPublisher;
use runtime::{FakeRuntimeAdapter, FakeRuntimeConfig, StubRuntimeFactory};

#[test]
fn conversation_handler_anchors_retry_scheduled_at_before_committing_retry_pending() {
    install_runtime_declarations(&RUNTIMES);
    install_connector_declarations(&CONNECTOR_DECLARATIONS);

    let root = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
    let home = Home::at_user_home(root.path().to_path_buf());
    let acme = ProjectSlug::parse("acme").unwrap();
    let company_dir = home.company_dir(&acme);
    instrukt_core::fsx::create_dir_all(home.state_dir()).unwrap();
    instrukt_core::fsx::create_dir_all(&company_dir).unwrap();
    instrukt_core::fsx::write(
        home.global_config(),
        format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner:\n  runtime: t3\nnats:\n  local:\n    url: nats://127.0.0.1:4222\n"
        ),
    )
    .unwrap();
    instrukt_core::fsx::write(
        company_dir.join(COMPANY_DOCUMENT),
        format!(
            "schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\nconnectors:\n  slack:\n    kind: slack\n    handle: '@acme'\n"
        ),
    )
    .unwrap();
    instrukt_test_support::repo::git(&company_dir, ["init", "--quiet", "--initial-branch=main"])
        .unwrap();
    instrukt_test_support::repo::git(&company_dir, ["add", COMPANY_DOCUMENT]).unwrap();
    instrukt_test_support::repo::git(&company_dir, ["commit", "--quiet", "-m", "init company"])
        .unwrap();
    index::write_assistance_index(&home).unwrap();

    let candidate = Admitted::load(&home).unwrap();
    assert!(
        candidate.complete,
        "admitted generation must be complete: {:?}",
        candidate.findings
    );
    assert!(
        candidate
            .generation
            .company(&acme)
            .is_some_and(|c| c.connectors.iter().any(|e| e.key == "slack")),
        "admitted company must retain its slack connector"
    );
    let current = Current::new(candidate.generation);

    let t0: Timestamp = "2030-01-01T10:08:00Z".parse().unwrap();

    let fake_adapter = Arc::new(FakeRuntimeAdapter::new(FakeRuntimeConfig::default()));
    let adapter: Arc<dyn RuntimeAdapter> = Arc::clone(&fake_adapter) as Arc<dyn RuntimeAdapter>;
    let runtimes = RuntimeRegistry::new().with(Arc::new(StubRuntimeFactory { adapter }));

    // Reactive clock: returns t0 while retry_count == 0 and jumps +10 min the
    // instant mark_retry_pending commits retry_count > 0, simulating an observer
    // advancing INSTRUKT_NOW immediately upon observing the SQLite increment.
    let clock_home = home.clone();
    let clock: Arc<dyn Fn() -> Timestamp + Send + Sync> = Arc::new(move || {
        let committed_retry = StateDb::open(&clock_home)
            .ok()
            .and_then(|db| {
                let count: i64 = db
                    .conn()
                    .query_row(
                        "SELECT retry_count FROM conversation_turns WHERE company='acme' AND connector='slack' AND conversation='D26' AND message='m1'",
                        [],
                        |r| r.get(0),
                    )
                    .ok()?;
                Some(count > 0)
            })
            .unwrap_or(false);
        if committed_retry {
            t0 + SignedDuration::from_mins(10)
        } else {
            t0
        }
    });

    let ports = Ports::new(
        vec![instrukt_company::RegisteredKind {
            declaration: &SLACK_DECLARATION,
            build: build_stub_kind,
        }],
        instrukt_outside::CallMeter::new(),
    );
    let (supervise_tx, _supervise_rx) = mpsc::channel(4);
    let mut supervision = ports
        .start(CompanyStart {
            home: &home,
            current: &current,
            env: &Env::default(),
            clock: Arc::clone(&clock),
            publisher: Arc::new(NoopPublisher),
            supervise: supervise_tx,
        })
        .unwrap();
    supervision.check();
    let handler = ports
        .conversation_handler(ConversationConsumerContext {
            home: home.clone(),
            current,
            env: Env::default(),
            runtimes,
            clock,
            session_attribution: None,
        })
        .unwrap();

    let wire = InboundConversationMessage {
        company: "acme".to_owned(),
        incoming: Incoming {
            connector: "slack".to_owned(),
            conversation: "D26".to_owned(),
            message: "m1".to_owned(),
            sender: "U1".to_owned(),
            written_at: t0,
            text: "Generate the quarterly rollup.".to_owned(),
            is_direct: true,
            thread: None,
            attachments: Vec::new(),
            registration: None,
            reply_reference: None,
        },
    };
    let make_delivery = |delivered| KeyedDelivery {
        payload: serde_json::to_vec(&wire).unwrap(),
        sequence: 1,
        delivered,
        published: t0,
    };

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    // Pass 1: establish the conversation binding and dispatched turn through the public handler.
    let (shutdown_tx1, shutdown_rx1) = watch::channel(false);
    *fake_adapter.on_dispatched.lock().unwrap() = Some(shutdown_tx1);
    let _ = rt.block_on(handler.handle(make_delivery(1), shutdown_rx1));
    *fake_adapter.on_dispatched.lock().unwrap() = None;
    let session = fake_adapter.created.lock().unwrap()[0].clone();
    let cmd_id = fake_adapter.created_command_ids.lock().unwrap()[0].clone();

    // Pass 2: the dispatched turn ends in failure at t0; the reactive clock jumps +10 min on commit.
    *fake_adapter.override_thread.lock().unwrap() = Some(Thread {
        session,
        project_id: Some("proj-1".into()),
        title: Some("Acme".into()),
        lifecycle: ThreadLifecycle::from_observation(
            SessionState::InputReady,
            Presence::Present,
            None,
        )
        .unwrap(),
        branch: None,
        worktree: None,
        provider: None,
        model: None,
        interrupted: false,
        settled: false,
        settled_at: None,
        native_status: SessionState::InputReady.as_str().to_owned(),
        run_id: None,
        recent_turns: vec![ObservedTurn {
            run_id: RunId::parse("run-1").unwrap(),
            input_id: Some(InputId::parse(&cmd_id).unwrap()),
            state: TurnState::Failed {
                started_at: Some(t0),
                completed_at: t0,
            },
        }],
        activity: None,
    });
    let (_shutdown_tx, shutdown_rx) = watch::channel(false);
    let outcome = rt.block_on(handler.handle(make_delivery(3), shutdown_rx));
    drop(handler);
    drop(supervision);

    // Retry delay derives from JetStream's delivery count (`delivered = 3` ->
    // `FAILED_RETRY_DELAY * 2^(3 - 1) = 480s`) rather than the DB `retry_count`
    // (`0`), while `scheduled_at` is sampled at `t0` before `mark_retry_pending`.
    let expected_delay = Duration::from_secs((FAILED_RETRY_DELAY * 4).as_secs().max(0) as u64);
    assert_eq!(
        outcome,
        KeyedOutcome::RetryAfter {
            delay: expected_delay,
            scheduled_at: t0,
        }
    );

    let db = StateDb::open(&home).unwrap();
    let (status, retry_count, updated_at): (String, i64, String) = db
        .conn()
        .query_row(
            "SELECT attempt_status, retry_count, updated_at FROM conversation_turns WHERE company='acme' AND connector='slack' AND conversation='D26' AND message='m1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        AttemptStatus::parse(&status),
        Some(AttemptStatus::RetryPending)
    );
    assert_eq!(retry_count, 1);
    assert_eq!(updated_at.parse::<Timestamp>().unwrap(), t0);
}
