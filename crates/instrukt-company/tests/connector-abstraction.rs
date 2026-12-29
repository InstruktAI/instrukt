//! Integration tests verifying provider-neutral connector registration,
//! `connector.<key>` outside-call metering, lazy kind construction, and
//! `TargetKind::Direct { recipient }` vs `TargetKind::Channel` routing in
//! operator alerts.

use std::error::Error;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use instrukt_company::RegisteredKind;
use instrukt_company::conversations::{
    OutreachContext, OutreachRequest, OutreachTarget, Ports, send_outreach,
};
use instrukt_connector::{
    Admission, AnswerError, AnswerReceipt, CapturedSource, Connector, ConnectorError,
    ContextSelector, Declaration, Declared, DirectMessageError, DirectMessageReceipt, Inbox, Kind,
    Limits, Place, ResolvedTarget, SecretResolver, TargetError, TargetKind, TargetSpec,
};
use instrukt_core::config::{
    Admitted, COMPANY_DOCUMENT, COMPANY_SCHEMA_VERSION, ConnectorNotify, Current, Env,
    GLOBAL_SCHEMA_VERSION, NativeCapabilities, RuntimeDeclaration, install_connector_declarations,
    install_runtime_declarations,
};
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_runner::interfaces::{CompanyPorts, CompanyStart};
use jiff::Timestamp;
use tokio::sync::{mpsc, watch};

type TestResult = Result<(), Box<dyn Error>>;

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

static UNUSED_DECLARATION: Declaration = Declaration {
    key: "unused",
    transport: instrukt_connector::Transport::Connection,
    message_chars: 1_000,
    fields: &[],
    setup: "",
    manifest: None,
};
static TEAMS_DECLARATION: Declaration = Declaration {
    key: "teams",
    transport: instrukt_connector::Transport::Connection,
    message_chars: 10,
    fields: &[],
    setup: "",
    manifest: None,
};
static CONNECTOR_DECLARATIONS: [&Declaration; 2] = [&UNUSED_DECLARATION, &TEAMS_DECLARATION];

static SERIAL: Mutex<()> = Mutex::new(());
static UNUSED_BUILDS: AtomicUsize = AtomicUsize::new(0);
static LAST_CALLERS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static RECORDED_DMS: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
static RECORDED_ANSWERS: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
static RECORDED_WAITING: Mutex<Vec<Option<String>>> = Mutex::new(Vec::new());

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[path = "support/publisher.rs"]
mod publisher;

use publisher::NoopPublisher;

struct RecordingTeamsConnector;

#[async_trait::async_trait]
impl Connector for RecordingTeamsConnector {
    fn limits(&self) -> Limits {
        Limits {
            message_chars: 10,
            working_refresh: None,
        }
    }

    async fn listen(
        &self,
        _inbox: Arc<dyn Inbox>,
        mut shutdown: watch::Receiver<bool>,
    ) -> Result<(), ConnectorError> {
        let _ = shutdown.wait_for(|stopped| *stopped).await;
        Ok(())
    }

    async fn admit(&self, _sender: &str) -> Admission {
        Admission::NotOwn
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
        conversation: &str,
        part: &str,
        origin: Option<&instrukt_connector::PostOrigin>,
        _context: instrukt_connector::RequestContext<'_>,
    ) -> Result<AnswerReceipt, AnswerError> {
        lock(&RECORDED_WAITING).push(origin.and_then(|origin| origin.answer_to.clone()));
        lock(&RECORDED_ANSWERS).push((conversation.to_owned(), part.to_owned()));
        Ok(AnswerReceipt::default())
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

    async fn direct_message(
        &self,
        recipient: &str,
        text: &str,
        _context: instrukt_connector::RequestContext<'_>,
    ) -> Result<DirectMessageReceipt, DirectMessageError> {
        lock(&RECORDED_DMS).push((recipient.to_owned(), text.to_owned()));
        Ok(DirectMessageReceipt::default())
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

    async fn resolve_target(
        &self,
        spec: &TargetSpec,
        _context: instrukt_connector::RequestContext<'_>,
    ) -> Result<ResolvedTarget, TargetError> {
        match spec {
            TargetSpec::Email(email) if email == "alice@acme.test" => Ok(ResolvedTarget {
                conversation: "19:dm-thread@thread.v2".into(),
                display: email.clone(),
                kind: TargetKind::Direct {
                    recipient: "aad-user-42".into(),
                },
                reply_reference: None,
            }),
            TargetSpec::Channel(name) => Ok(ResolvedTarget {
                conversation: format!("19:{name}@thread.tacv2"),
                display: format!("#{name}"),
                kind: TargetKind::Channel,
                reply_reference: None,
            }),
            _ => Err(TargetError::NotFound("unknown target".into())),
        }
    }
}

struct TeamsKind;

#[async_trait::async_trait]
impl Kind for TeamsKind {
    fn declaration(&self) -> &'static Declaration {
        &TEAMS_DECLARATION
    }

    fn open(
        &self,
        _company: &str,
        _connector: &str,
        _declared: &Declared,
        _secrets: &dyn SecretResolver,
    ) -> Result<Box<dyn Connector>, ConnectorError> {
        Ok(Box::new(RecordingTeamsConnector))
    }
}

fn build_unused_kind(
    _ctx: instrukt_company::KindBuildContext<'_>,
) -> Result<Box<dyn Kind>, ConnectorError> {
    UNUSED_BUILDS.fetch_add(1, Ordering::SeqCst);
    Err(ConnectorError::new("unused kind should not be built"))
}

fn build_teams_kind(
    ctx: instrukt_company::KindBuildContext<'_>,
) -> Result<Box<dyn Kind>, ConnectorError> {
    lock(&LAST_CALLERS).push(ctx.caller.to_owned());
    Ok(Box::new(TeamsKind))
}

fn setup_company_home() -> Result<(tempfile::TempDir, Home, ProjectSlug), Box<dyn Error>> {
    install_runtime_declarations(&RUNTIMES);
    install_connector_declarations(&CONNECTOR_DECLARATIONS);

    let root = instrukt_core::fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(root.path().to_path_buf());
    let acme = ProjectSlug::parse("acme")?;
    let company_dir = home.company_dir(&acme);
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
            "schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\nconnectors:\n  teams:\n    kind: teams\n    handle: '@office'\n"
        ),
    )?;
    Ok((root, home, acme))
}

#[test]
fn ports_start_meters_each_kind_under_its_own_declaration_key() -> TestResult {
    let _guard = lock(&SERIAL);
    let (_root, home, _acme) = setup_company_home()?;
    lock(&LAST_CALLERS).clear();

    let candidate = Admitted::load(&home)?;
    let current = Current::new(candidate.generation);
    let fixed: Timestamp = "2030-01-01T10:00:00Z".parse()?;
    let clock: Arc<dyn Fn() -> Timestamp + Send + Sync> = Arc::new(move || fixed);
    let ports = Ports::new(
        vec![RegisteredKind {
            declaration: &TEAMS_DECLARATION,
            build: build_teams_kind,
        }],
        instrukt_outside::CallMeter::new(),
    );
    let (supervise_tx, _supervise_rx) = mpsc::channel(4);
    let _supervision = ports.start(CompanyStart {
        home: &home,
        current: &current,
        env: &Env::default(),
        clock,
        publisher: Arc::new(NoopPublisher),
        supervise: supervise_tx,
    })?;

    assert_eq!(*lock(&LAST_CALLERS), vec!["connector.teams".to_owned()]);
    Ok(())
}

#[test]
fn a_question_names_the_asking_session_on_any_connector_that_can_message_a_person() -> TestResult {
    let _guard = lock(&SERIAL);
    let (_root, home, acme) = setup_company_home()?;
    lock(&RECORDED_WAITING).clear();
    let builders = [RegisteredKind {
        declaration: &TEAMS_DECLARATION,
        build: build_teams_kind,
    }];
    let meter = instrukt_outside::CallMeter::new();
    let asking = "t3:asking".parse()?;
    let send = |caller, reply_to_me| {
        send_outreach(
            &OutreachContext {
                home: &home,
                caller,
                target: OutreachTarget {
                    company: Some(&acme),
                    connector: Some("teams"),
                },
                builders: &builders,
                env_lookup: &|_| None,
                meter: &meter,
                now: Timestamp::UNIX_EPOCH,
            },
            OutreachRequest {
                to: "alice@acme.test",
                text: "Who's off?",
                reply_to_me,
                first: false,
            },
        )
    };
    send(Some(&asking), true)?;
    send(Some(&asking), false)?;
    assert!(send(None, true).is_err());
    assert_eq!(
        *lock(&RECORDED_WAITING),
        [Some("t3:asking".to_owned()), None]
    );
    Ok(())
}

#[test]
fn operator_alerts_use_recipient_for_dms_split_channels_and_skip_unrelated_kinds() -> TestResult {
    let _guard = lock(&SERIAL);
    let (_root, home, acme) = setup_company_home()?;
    UNUSED_BUILDS.store(0, Ordering::SeqCst);
    lock(&RECORDED_DMS).clear();
    lock(&RECORDED_ANSWERS).clear();
    lock(&LAST_CALLERS).clear();

    let ports = Ports::new(
        vec![
            RegisteredKind {
                declaration: &UNUSED_DECLARATION,
                build: build_unused_kind,
            },
            RegisteredKind {
                declaration: &TEAMS_DECLARATION,
                build: build_teams_kind,
            },
        ],
        instrukt_outside::CallMeter::new(),
    );
    let now: Timestamp = "2030-01-01T10:00:00Z".parse()?;

    // Direct target routes to `direct_message` using `TargetKind::Direct { recipient }`, never `conversation`.
    ports.send_operator_alert(
        &home,
        &Env::default(),
        &ConnectorNotify {
            company: acme.clone(),
            connector: ProjectSlug::parse("teams")?,
            target: "alice@acme.test".into(),
        },
        "alert body",
        now,
    )?;
    assert_eq!(UNUSED_BUILDS.load(Ordering::SeqCst), 0);
    assert_eq!(
        *lock(&RECORDED_DMS),
        vec![("aad-user-42".to_owned(), "alert body".to_owned())]
    );
    assert!(lock(&RECORDED_ANSWERS).is_empty());

    // Channel target splits to `connector.limits().message_chars` (10) and posts via `answer`.
    lock(&RECORDED_DMS).clear();
    ports.send_operator_alert(
        &home,
        &Env::default(),
        &ConnectorNotify {
            company: acme,
            connector: ProjectSlug::parse("teams")?,
            target: "#knowledge".into(),
        },
        "1234567890abcdef",
        now,
    )?;
    assert!(lock(&RECORDED_DMS).is_empty());
    assert_eq!(
        *lock(&RECORDED_ANSWERS),
        vec![
            (
                "19:knowledge@thread.tacv2".to_owned(),
                "1234567890".to_owned()
            ),
            ("19:knowledge@thread.tacv2".to_owned(), "abcdef".to_owned()),
        ]
    );
    assert_eq!(UNUSED_BUILDS.load(Ordering::SeqCst), 0);
    Ok(())
}
