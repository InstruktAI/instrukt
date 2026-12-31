//! A company `acme` with one Slack connector, and its conversation handler
//! driven through the crate's ports: the runtime and the connector are doubles,
//! and the test hands messages over as the broker does.

use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use instrukt_company::conversations::{InboundConversationMessage, Ports};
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
use instrukt_core::ids::ProjectSlug;
use instrukt_runner::consumers::{KeyedDelivery, KeyedHandler, KeyedOutcome};
use instrukt_runner::interfaces::{
    CompanyPorts, CompanyStart, CompanySupervision, ConversationConsumerContext,
};
use instrukt_runner::runtime::{RuntimeAdapter, RuntimeRegistry};
use jiff::Timestamp;
use tokio::sync::{mpsc, watch};

use crate::index;
use crate::publisher::NoopPublisher;
use crate::runtime::{FakeRuntimeAdapter, StubRuntimeFactory};

pub type Result<T = (), E = Box<dyn Error + Send + Sync>> = std::result::Result<T, E>;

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
        Err(AnswerError::new("no test of the handler posts an answer"))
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

#[async_trait]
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
    _ctx: instrukt_company::KindBuildContext<'_>,
) -> Result<Box<dyn Kind>, ConnectorError> {
    Ok(Box::new(StubKind))
}

/// The home of `acme`, its company document also holding `settings`.
pub fn company_home(settings: &str) -> Result<(tempfile::TempDir, Home)> {
    install_runtime_declarations(&RUNTIMES);
    install_connector_declarations(&CONNECTOR_DECLARATIONS);
    let root = instrukt_core::fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(root.path().to_path_buf());
    let company_dir = home.company_dir(&ProjectSlug::parse("acme")?);
    instrukt_core::fsx::create_dir_all(home.state_dir())?;
    instrukt_core::fsx::create_dir_all(&company_dir)?;
    instrukt_core::fsx::write(
        home.global_config(),
        format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner:\n  runtime: t3\nnats:\n  local:\n    url: nats://127.0.0.1:4222\n"
        ),
    )?;
    instrukt_core::fsx::write(
        company_dir.join(COMPANY_DOCUMENT),
        format!(
            "schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\n{settings}connectors:\n  slack:\n    kind: slack\n    handle: '@acme'\n"
        ),
    )?;
    for args in [
        &["init", "--quiet", "--initial-branch=main"][..],
        &["add", COMPANY_DOCUMENT],
        &["commit", "--quiet", "-m", "init company"],
    ] {
        instrukt_test_support::repo::git(&company_dir, args)?;
    }
    index::write_assistance_index(&home)?;
    Ok((root, home))
}

/// The conversation handler of the company in `home`, hosted.
pub struct Hosted {
    pub handler: Arc<dyn KeyedHandler>,
    _supervision: Box<dyn CompanySupervision>,
}

pub fn host(
    home: &Home,
    runtime: &Arc<FakeRuntimeAdapter>,
    clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
) -> Result<Hosted> {
    // As the runner does before its workers open the database.
    drop(instrukt_core::state_db::StateDb::open(home)?);
    let candidate = Admitted::load(home)?;
    if !candidate.complete {
        return Err(format!("the company is not admitted: {:?}", candidate.findings).into());
    }
    let current = Current::new(candidate.generation);
    let adapter: Arc<dyn RuntimeAdapter> = Arc::clone(runtime) as Arc<dyn RuntimeAdapter>;
    let runtimes = RuntimeRegistry::new().with(Arc::new(StubRuntimeFactory { adapter }));
    let ports = Ports::new(
        vec![instrukt_company::RegisteredKind {
            declaration: &SLACK_DECLARATION,
            build: build_stub_kind,
        }],
        instrukt_outside::CallMeter::new(),
    );
    let (supervise, _supervised) = mpsc::channel(4);
    let mut supervision = ports.start(CompanyStart {
        home,
        current: &current,
        env: &Env::default(),
        clock: Arc::clone(&clock),
        publisher: Arc::new(NoopPublisher),
        supervise,
    })?;
    supervision.check();
    let handler = ports.conversation_handler(ConversationConsumerContext {
        home: home.clone(),
        current,
        env: Env::default(),
        runtimes,
        clock,
        session_attribution: None,
    })?;
    Ok(Hosted {
        handler,
        _supervision: supervision,
    })
}

/// The `delivered`th delivery of `message`, which a member wrote in the
/// direct message `conversation` at `at`.
pub fn delivery(
    conversation: &str,
    message: &str,
    delivered: u64,
    at: Timestamp,
) -> Result<KeyedDelivery> {
    let wire = InboundConversationMessage {
        company: "acme".to_owned(),
        incoming: Incoming {
            connector: "slack".to_owned(),
            conversation: conversation.to_owned(),
            message: message.to_owned(),
            sender: "U1".to_owned(),
            sender_display: None,
            written_at: at,
            text: "Generate the quarterly rollup.".to_owned(),
            is_direct: true,
            thread: None,
            attachments: Vec::new(),
            registration: None,
            reply_reference: None,
            edit: None,
            channel: None,
        },
        visitor_trigger: None,
    };
    Ok(KeyedDelivery {
        payload: serde_json::to_vec(&wire)?,
        sequence: 1,
        delivered,
        published: at,
    })
}

/// Hands `delivery` to the handler until `reached`, then stops it as a
/// stopping runner does. A handler that never gets there fails the test.
pub async fn handle_until(
    handler: &Arc<dyn KeyedHandler>,
    delivery: KeyedDelivery,
    what: &str,
    reached: impl Fn() -> bool,
) -> Result<KeyedOutcome> {
    let (stop, stopped) = watch::channel(false);
    let handler = Arc::clone(handler);
    let handled = tokio::spawn(async move { handler.handle(delivery, stopped).await });
    let waited = until(what, reached).await;
    stop.send_replace(true);
    let outcome = handled.await?;
    waited.map(|()| outcome)
}

/// Waits for `reached`; the bound is there for a broken program.
pub async fn until(what: &str, reached: impl Fn() -> bool) -> Result {
    tokio::time::timeout(Duration::from_secs(30), async {
        while !reached() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .map_err(|_| format!("timed out waiting for {what}").into())
}
