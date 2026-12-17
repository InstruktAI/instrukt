//! Focused crate integration test verifying that company conversation retry
//! scheduling samples `scheduled_at` strictly before committing the observable
//! `retry_count` increment in SQLite.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use instrukt_company::conversations::{
    AttemptStatus, FAILED_RETRY_DELAY, InboundConversationMessage, Ports, key,
};
use instrukt_connector::{
    Admission, AnswerError, AnswerReceipt, CapturedSource, Connector, ConnectorError,
    ContextSelector, Declaration, Declared, Inbox, Incoming, Kind, Limits, Place, SecretResolver,
};
use instrukt_core::config::{
    Admitted, AgentSelection, COMPANY_DOCUMENT, COMPANY_SCHEMA_VERSION, Current, Env,
    GLOBAL_SCHEMA_VERSION, NativeCapabilities, RuntimeDeclaration, install_connector_declarations,
    install_runtime_declarations,
};
use instrukt_core::home::Home;
use instrukt_core::ids::{InputId, ProjectSlug, RunId, SessionRef};
use instrukt_core::interfaces::{CallerIdentity, CallerIdentityLookup};
use instrukt_core::state_db::StateDb;
use instrukt_core::state_db::rusqlite::params;
use instrukt_runner::consumers::{KeyedDelivery, KeyedOutcome};
use instrukt_runner::interfaces::{
    CompanyPorts, CompanyStart, ConversationConsumerContext, ConversationPublisher,
};
use instrukt_runner::runtime::{
    Capability, Conversation as RuntimeConversation, DeliveryRealization, DispatchError,
    ExecutionRootMode, ExecutionRootStatus, ObservedTurn, Presence, ProviderSnapshot,
    RuntimeAdapter, RuntimeError, RuntimeFactory, RuntimeRegistry, RuntimeStart,
    SelectionOperation, SendEvidence, SessionState, Thread, ThreadLifecycle, TurnState,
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
        Admission::NotOwn
    }

    async fn capture(
        &self,
        _conversation: &str,
        _message: &str,
        _text: &str,
        _context: instrukt_connector::RequestContext<'_>,
        _selector: &mut dyn ContextSelector,
    ) -> Result<CapturedSource, ConnectorError> {
        Err(ConnectorError::new("unused in reattached retry test"))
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

struct NoopPublisher;

impl ConversationPublisher for NoopPublisher {
    fn publish(&self, _msg_id: &str, _payload: Vec<u8>) -> Result<(), String> {
        Ok(())
    }
}

struct StubAdapter {
    thread: Thread,
}

impl CallerIdentityLookup for StubAdapter {
    fn caller_variables(&self) -> &'static [&'static str] {
        &[]
    }

    fn lookup_caller(&self, _env: &Env) -> Option<CallerIdentity> {
        None
    }
}

impl RuntimeAdapter for StubAdapter {
    fn runtime_name(&self) -> &'static str {
        "t3"
    }
    fn provider_snapshot(&self, _home: &Home) -> Result<ProviderSnapshot, RuntimeError> {
        Err(RuntimeError::Refused("stub".into()))
    }
    fn selection_realization(&self, _operation: SelectionOperation) -> String {
        "stub".into()
    }
    fn native_selection(&self, selection: &AgentSelection) -> AgentSelection {
        selection.clone()
    }
    fn launch_scope(&self, _home: &Home) -> String {
        "stub".into()
    }
    fn resolve_launch(
        &self,
        request: &RuntimeStart,
        _existing: Option<&SessionRef>,
    ) -> Result<RuntimeStart, RuntimeError> {
        Ok(request.clone())
    }
    fn accepted_start(&self, _request: &RuntimeStart) -> Result<bool, RuntimeError> {
        Ok(true)
    }
    fn create_thread(
        &self,
        _request: &RuntimeStart,
        _files: &[instrukt_runner::runtime::TurnFile],
    ) -> Result<SessionRef, RuntimeError> {
        Err(RuntimeError::Refused("stub".into()))
    }
    fn verify_start(&self, _request: &RuntimeStart, _thread: &Thread) -> Result<(), RuntimeError> {
        Ok(())
    }
    fn verify_placement(
        &self,
        _request: &RuntimeStart,
        _thread: &Thread,
    ) -> Result<(), RuntimeError> {
        Ok(())
    }
    fn verify_thread_project(
        &self,
        _checkout: &Path,
        _thread: &Thread,
        _key: Option<&str>,
    ) -> Result<(), RuntimeError> {
        Ok(())
    }
    fn execution_root(
        &self,
        _root: &Path,
        _mode: ExecutionRootMode,
    ) -> Result<ExecutionRootStatus, RuntimeError> {
        Err(RuntimeError::Refused("stub".into()))
    }
    fn delivery_realization(&self) -> DeliveryRealization {
        DeliveryRealization::Queued
    }
    fn supports(&self, _capability: Capability) -> bool {
        false
    }
    fn observe_send(
        &self,
        _session: &SessionRef,
        _input: &str,
        _command_id: Option<&str>,
    ) -> Result<SendEvidence, RuntimeError> {
        Ok(SendEvidence::Unresolved)
    }
    fn list(&self, _checkout: &Path) -> Result<Vec<Thread>, RuntimeError> {
        Ok(Vec::new())
    }
    fn dispatch_send(
        &self,
        _session: &SessionRef,
        _command_id: &str,
        _message: &str,
        _files: &[instrukt_runner::runtime::TurnFile],
        before_frame: &mut (dyn FnMut() -> Result<(), RuntimeError> + Send),
    ) -> Result<(), DispatchError> {
        before_frame().map_err(DispatchError::BeforeFrame)?;
        Ok(())
    }
    fn send(&self, _session: &SessionRef, _text: &str) -> Result<(), RuntimeError> {
        Ok(())
    }
    fn read_state(&self, _session: &SessionRef) -> Result<Thread, RuntimeError> {
        Ok(self.thread.clone())
    }
    fn read_state_within(
        &self,
        session: &SessionRef,
        _timeout: Duration,
    ) -> Result<Thread, RuntimeError> {
        self.read_state(session)
    }
    fn read_conversation(&self, session: &SessionRef) -> Result<RuntimeConversation, RuntimeError> {
        Ok(RuntimeConversation {
            session: session.clone(),
            messages: Vec::new(),
            limit: 0,
            bounded: false,
        })
    }
    fn send_certainly_rejected(&self, _session: &SessionRef, error: &RuntimeError) -> bool {
        matches!(error, RuntimeError::CommandPreviouslyRejected { .. })
    }
}

struct StubRuntimeFactory {
    adapter: Arc<dyn RuntimeAdapter>,
}

impl RuntimeFactory for StubRuntimeFactory {
    fn runtime_name(&self) -> &'static str {
        "t3"
    }

    fn create(&self, _env: &Env) -> Arc<dyn RuntimeAdapter> {
        Arc::clone(&self.adapter)
    }
}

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
    instrukt_core::git::run(&company_dir, ["init", "--quiet", "--initial-branch=main"]).unwrap();
    instrukt_core::git::run(&company_dir, ["config", "user.email", "test@example.com"]).unwrap();
    instrukt_core::git::run(&company_dir, ["config", "user.name", "Test"]).unwrap();
    instrukt_core::git::run(&company_dir, ["add", COMPANY_DOCUMENT]).unwrap();
    instrukt_core::git::run(&company_dir, ["commit", "--quiet", "-m", "init company"]).unwrap();
    instrukt_core::fsx::write(
        home.index_file(),
        "schema_version: 3\nsnippets:\n- id: company/procedure/assistance\n  description: Assist.\n  type: procedure\n  scope: global\n  domain: company\n  path: company/procedure/assistance.md\n  source_project: demo\n  role: company-agent\n",
    )
    .unwrap();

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

    let session: SessionRef = "t3:s-retry-anchor".parse().unwrap();
    let t0: Timestamp = "2030-01-01T10:08:00Z".parse().unwrap();
    let semantic_key = key(&acme, "slack", "D26");
    let t0_stamp = format!("{t0:.9}");
    let mut db = StateDb::open(&home).unwrap();
    db.write::<_, instrukt_core::state_db::StateDbError>(|tx| {
        tx.execute(
            "INSERT INTO connected_conversations(company,connector,conversation,semantic_key,request,session,role,session_scope,turns_pruned)
             VALUES ('acme','slack','D26',?1,NULL,?2,'company-agent','conversation',0)",
            params![semantic_key, session.to_string()],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO conversation_turns(company,connector,conversation,message,sender,sender_name,sender_email,sender_is_admin,is_direct,attempt_status,retry_count,dispatch_command_id,observed_run_id,boundary,packet_ref,failure,updated_at)
             VALUES ('acme','slack','D26','m1','U1','Ada',NULL,0,1,'dispatched',0,'cmd-1',NULL,'0123456789abcdef0123456789abcdef',NULL,NULL,?1)",
            params![t0_stamp],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    drop(db);

    let thread = Thread {
        session: session.clone(),
        project_id: None,
        title: Some("Acme".into()),
        semantic_key: None,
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
            input_id: Some(InputId::parse("cmd-1").unwrap()),
            state: TurnState::Failed {
                started_at: Some(t0),
                completed_at: t0,
            },
        }],
        activity: None,
        native_details: serde_json::Value::Null,
    };
    let adapter: Arc<dyn RuntimeAdapter> = Arc::new(StubAdapter { thread });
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
    let delivery = KeyedDelivery {
        payload: serde_json::to_vec(&wire).unwrap(),
        sequence: 1,
        delivered: 3,
        published: t0,
    };
    let (_shutdown_tx, shutdown_rx) = watch::channel(false);

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let outcome = rt.block_on(handler.handle(delivery, shutdown_rx));
    drop(handler);
    drop(supervision);

    let expected_delay = Duration::from_secs(FAILED_RETRY_DELAY.as_secs().max(0) as u64);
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
