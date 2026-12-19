use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use async_trait::async_trait;
use instrukt_connector::{
    Admission, Attachment, AttachmentFetchError, CapturedSource, Connector, ConnectorError,
    ContextSelector, FetchedAttachment, Inbox, Incoming, Limits, Place, Sender,
};
use instrukt_core::config::{
    Admitted, COMPANY_DOCUMENT, COMPANY_SCHEMA_VERSION, GLOBAL_SCHEMA_VERSION, MediaTypeByteLimit,
    NativeCapabilities, RuntimeDeclaration, TurnFileLimits, install_runtime_declarations,
};
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, RoleName, SessionRef};
use instrukt_runner::runtime::{Presence, SessionState, TurnFile};
use instrukt_runner::state::RunnerState;
use jiff::Timestamp;
use tokio::sync::watch;

use super::super::_attachments::{PreparedAttachment, prepare_attachments, turn_files};
use super::super::_context::Captured;
use super::super::_delivery::{
    DeliveryContext, DispatchStep, FramedDelivery, ReplaySend, dispatch_once_blocking,
    execute_rollover, execute_succeed, frame_delivery, replay_dispatched_send,
    start_conversation_session,
};
use super::super::_store::{Conversation, TurnKey, ensure_binding, reread};
use super::super::_transcribe::{AudioInput, TranscribeError, Transcriber};
use super::{COMPANY_AGENT_ROLE, packet_for};

const LIMITS: TurnFileLimits = TurnFileLimits {
    min_bytes: 1,
    max_bytes: 50 * 1024 * 1024,
    max_files: 100,
    max_name_units: 255,
    max_media_type_units: 100,
    media_type_totals: &[MediaTypeByteLimit {
        media_types: &["image/png"],
        max_bytes: 80 * 1024 * 1024,
    }],
};
static TEST_RUNTIME: RuntimeDeclaration = RuntimeDeclaration {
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
    turn_files: Some(LIMITS),
    shipped_yaml: "",
    legacy_history_normalizer: None,
};
static TEST_RUNTIMES: [&RuntimeDeclaration; 1] = [&TEST_RUNTIME];

pub(super) fn install_test_runtimes() {
    install_runtime_declarations(&TEST_RUNTIMES);
}

struct RecordingConnector {
    fetches: AtomicUsize,
}
#[async_trait]
impl Connector for RecordingConnector {
    fn limits(&self) -> Limits {
        Limits {
            message_chars: 1000,
            working_refresh: None,
        }
    }
    async fn listen(
        &self,
        _: Arc<dyn Inbox>,
        _: watch::Receiver<bool>,
    ) -> Result<(), ConnectorError> {
        Ok(())
    }
    async fn admit(&self, _: &str) -> Admission {
        Admission::NotOwn
    }
    async fn capture(
        &self,
        _: &str,
        _: &str,
        t: &str,
        _: instrukt_connector::RequestContext<'_>,
        _: &mut dyn ContextSelector,
    ) -> Result<CapturedSource, ConnectorError> {
        Ok(CapturedSource {
            display: None,
            fallback_label: None,
            text: t.into(),
            selected_newest_first: Vec::new(),
            attachments: None,
        })
    }
    async fn answer(
        &self,
        _: &str,
        _: &str,
        _: Option<&instrukt_connector::PostOrigin>,
        _: instrukt_connector::RequestContext<'_>,
    ) -> Result<instrukt_connector::AnswerReceipt, instrukt_connector::AnswerError> {
        Ok(Default::default())
    }
    async fn turn_away(
        &self,
        _: &str,
        _: &str,
        _: instrukt_connector::RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        Ok(())
    }
    async fn unavailable_notice(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: instrukt_connector::RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        Ok(())
    }
    fn place(&self, c: &str, m: &str) -> Place {
        Place(c.into(), m.into())
    }
    async fn status(
        &self,
        _: &Place,
        _: Option<&str>,
        _: instrukt_connector::RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        Ok(())
    }
    async fn fetch_attachment(
        &self,
        _: &str,
        _: &str,
        _: &Attachment,
        _: usize,
        _: instrukt_connector::RequestContext<'_>,
    ) -> Result<FetchedAttachment, AttachmentFetchError> {
        self.fetches.fetch_add(1, Ordering::SeqCst);
        Ok(FetchedAttachment {
            bytes: b"SECRET_COMPANY_PDF_CONTENT".to_vec(),
            media_type: Some("application/pdf".into()),
            name: Some("brief.pdf".into()),
        })
    }
}

struct NoopTranscriber;
#[async_trait]
impl Transcriber for NoopTranscriber {
    async fn transcribe(
        &self,
        _: &instrukt_core::config::LlmEndpointConfig,
        _: AudioInput,
    ) -> Result<String, TranscribeError> {
        Err(TranscribeError::CannotTranscribe { detail: "unused" })
    }
}

struct Fixture {
    _root: tempfile::TempDir,
    home: Home,
    admitted: Admitted,
    state: RunnerState,
    now: Timestamp,
    binding: Conversation,
    connector: RecordingConnector,
    incoming: Incoming,
    sender: Sender,
    framed: FramedDelivery,
    files: Vec<TurnFile>,
    adapter: super::StubAdapter,
}

impl Fixture {
    async fn new(fail_first_create: bool) -> Self {
        install_runtime_declarations(&TEST_RUNTIMES);
        crate::install_test_connectors();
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
        instrukt_core::git::run(&company_dir, ["init", "--quiet", "--initial-branch=main"])
            .unwrap();
        instrukt_core::git::run(&company_dir, ["config", "user.email", "test@example.com"])
            .unwrap();
        instrukt_core::git::run(&company_dir, ["config", "user.name", "Test"]).unwrap();
        instrukt_core::git::run(&company_dir, ["add", COMPANY_DOCUMENT]).unwrap();
        instrukt_core::git::run(&company_dir, ["commit", "--quiet", "-m", "init company"]).unwrap();
        let index_version = instrukt_core::index::GlobalIndex::default().schema_version;
        instrukt_core::fsx::write(
            home.index_file(),
            format!(
                "schema_version: {index_version}\nsnippets:\n- id: company/procedure/assistance\n  description: Assist.\n  type: procedure\n  scope: global\n  domain: company\n  path: company/procedure/assistance.md\n  source_project: demo\n  role: company-agent\n"
            ),
        )
        .unwrap();
        let admitted = Admitted::load(&home).unwrap().generation;
        let state = RunnerState::new(&home);
        let now: Timestamp = "2026-11-28T10:00:00Z".parse().unwrap();
        let role = RoleName::parse(COMPANY_AGENT_ROLE).unwrap();
        let binding = ensure_binding(
            &state,
            &acme,
            "slack",
            "D1",
            None,
            &role,
            instrukt_core::config::SessionScope::Conversation,
        )
        .unwrap();

        let connector = RecordingConnector {
            fetches: AtomicUsize::new(0),
        };
        let k = TurnKey {
            company: &acme,
            connector: "slack",
            conversation: "D1",
            message: "m1",
        };
        let incoming = Incoming {
            connector: "slack".into(),
            conversation: "D1".into(),
            thread: None,
            message: "m1".into(),
            sender: "U1".into(),
            text: "Please read this.".into(),
            written_at: now,
            is_direct: true,
            attachments: vec![Attachment {
                id: "F1".into(),
                name: "brief.pdf".into(),
                media_type: "application/pdf".into(),
                size: Some(26),
                locator: None,
            }],
            registration: None,
            reply_reference: None,
        };
        let prepared: Arc<[PreparedAttachment]> = Arc::from(
            prepare_attachments(
                &connector,
                &NoopTranscriber,
                admitted.llm_transcription(),
                Some(&LIMITS),
                &k,
                &incoming.attachments,
                instrukt_connector::RequestContext::default(),
            )
            .await
            .unwrap(),
        );
        let files = turn_files(&prepared);
        let sender = Sender {
            name: "Ada".into(),
            email: None,
            is_admin: false,
        };
        let captured = Captured {
            display: None,
            fallback_label: Some("Slack thread".into()),
            text: incoming.text.clone(),
            accompanying: Default::default(),
            attachments: None,
        };
        let framed =
            frame_delivery(&state, &binding, &incoming, &sender, &captured, &prepared).unwrap();
        let adapter = super::StubAdapter::recording(fail_first_create);
        Self {
            _root: root,
            home,
            admitted,
            state,
            now,
            binding,
            connector,
            incoming,
            sender,
            framed,
            files,
            adapter,
        }
    }

    fn delivery_ctx(&self) -> DeliveryContext<'_> {
        DeliveryContext {
            home: &self.home,
            admitted: &self.admitted,
            adapter: &self.adapter,
            binding: &self.binding,
            incoming: &self.incoming,
            sender: &self.sender,
            framed: &self.framed,
            turn_files: &self.files,
            now: self.now,
            session_attribution: None,
        }
    }
}

#[tokio::test]
async fn opening_retry_reuses_turn_files_without_second_fetch() {
    let f = Fixture::new(true).await;
    assert_eq!(f.connector.fetches.load(Ordering::SeqCst), 1);
    assert_eq!(f.files.len(), 1);
    assert!(f.framed.packet_ref.is_some());
    assert_eq!(
        packet_for(&f.framed.content, &f.framed.boundary),
        f.framed.packet_ref
    );

    let ctx = f.delivery_ctx();
    assert!(start_conversation_session(&ctx).is_err());
    let _ = start_conversation_session(&ctx).unwrap();

    assert_eq!(f.connector.fetches.load(Ordering::SeqCst), 1);
    let created = f.adapter.created_files.lock().unwrap();
    assert_eq!(created.len(), 2);
    assert_eq!(created[0], f.files);
    assert_eq!(created[1], f.files);
}

#[tokio::test]
async fn persisted_conversation_request_holds_zero_file_bytes() {
    let f = Fixture::new(false).await;
    let _ = start_conversation_session(&f.delivery_ctx()).unwrap();
    let stored_req = reread(&f.state, &f.binding)
        .unwrap()
        .unwrap()
        .request
        .unwrap();
    assert!(!stored_req.contains("SECRET_COMPANY_PDF_CONTENT"));
}

#[tokio::test]
async fn dispatch_returns_receiver_changed_when_unbound_binding_acquires_session_after_framing() {
    let f = Fixture::new(false).await;
    let new_session: SessionRef = "t3:s-successor".parse().unwrap();
    super::super::_store::set_binding_session(&f.state, &f.binding, &new_session, false).unwrap();
    let step = dispatch_once_blocking(&f.delivery_ctx());
    assert!(matches!(step, DispatchStep::ReceiverChanged));
    assert!(f.adapter.created_files.lock().unwrap().is_empty());
    assert!(f.adapter.dispatched_files.lock().unwrap().is_empty());
}

#[tokio::test]
async fn dispatch_returns_receiver_changed_when_binding_switches_session_after_framing() {
    let mut f = Fixture::new(false).await;
    let new_session: SessionRef = "t3:s-successor".parse().unwrap();
    super::super::_store::set_binding_session(&f.state, &f.binding, &new_session, false).unwrap();
    f.binding.session = Some("t3:s-old".parse().unwrap());
    let step = dispatch_once_blocking(&f.delivery_ctx());
    assert!(matches!(step, DispatchStep::ReceiverChanged));
    assert!(f.adapter.created_files.lock().unwrap().is_empty());
    assert!(f.adapter.dispatched_files.lock().unwrap().is_empty());
}

#[tokio::test]
async fn enriched_display_replaces_connector_fallback_title() {
    let f = Fixture::new(false).await;
    let _ = start_conversation_session(&f.delivery_ctx()).unwrap();
    assert_eq!(
        f.adapter.created_titles.lock().unwrap().as_slice(),
        &["acme · Slack thread"]
    );

    let enriched = Captured {
        display: Some(instrukt_connector::ConversationDisplay::Direct(
            "Ada".into(),
        )),
        fallback_label: Some("Slack thread".into()),
        text: f.incoming.text.clone(),
        accompanying: Default::default(),
        attachments: None,
    };
    let _ = frame_delivery(&f.state, &f.binding, &f.incoming, &f.sender, &enriched, &[]).unwrap();
    let bound = reread(&f.state, &f.binding).unwrap().unwrap();
    *f.adapter.next_session.lock().unwrap() = None;
    *f.adapter.presence.lock().unwrap() = (Presence::Present, SessionState::InputReady);
    execute_rollover(
        &f.home,
        &f.admitted,
        &f.adapter,
        &f.state,
        &bound,
        f.now,
        None,
    )
    .unwrap();
    assert_eq!(
        f.adapter.created_titles.lock().unwrap().as_slice(),
        &["acme · Slack thread", "acme · DM with Ada"]
    );
}

#[tokio::test]
async fn replay_dispatched_send_forwards_turn_files_to_adapter() {
    let f = Fixture::new(false).await;
    let (session, _) = start_conversation_session(&f.delivery_ctx()).unwrap();
    replay_dispatched_send(&ReplaySend {
        home: &f.home,
        adapter: &f.adapter,
        binding: &f.binding,
        session: &session,
        command_id: &f.framed.command_id,
        content: &f.framed.content,
        turn_files: &f.files,
        now: f.now,
    })
    .unwrap();
    assert_eq!(
        f.adapter.dispatched_files.lock().unwrap().as_slice(),
        &[f.files]
    );
}

#[tokio::test]
async fn rollover_launches_successor_with_empty_turn_files() {
    let f = Fixture::new(false).await;
    let _ = start_conversation_session(&f.delivery_ctx()).unwrap();
    let bound = reread(&f.state, &f.binding).unwrap().unwrap();
    *f.adapter.next_session.lock().unwrap() = None;
    *f.adapter.presence.lock().unwrap() = (Presence::Present, SessionState::InputReady);
    execute_rollover(
        &f.home,
        &f.admitted,
        &f.adapter,
        &f.state,
        &bound,
        f.now,
        None,
    )
    .unwrap();

    let created = f.adapter.created_files.lock().unwrap();
    assert_eq!(created.len(), 2);
    assert!(created[1].is_empty());
}

#[tokio::test]
async fn succession_launches_successor_with_empty_turn_files() {
    let f = Fixture::new(false).await;
    let _ = start_conversation_session(&f.delivery_ctx()).unwrap();
    let bound = reread(&f.state, &f.binding).unwrap().unwrap();
    *f.adapter.next_session.lock().unwrap() = None;
    *f.adapter.presence.lock().unwrap() = (Presence::Absent, SessionState::Gone);
    execute_succeed(
        &f.home,
        &f.admitted,
        &f.adapter,
        &f.state,
        &bound,
        f.now,
        None,
    )
    .unwrap();

    let created = f.adapter.created_files.lock().unwrap();
    assert_eq!(created.len(), 2);
    assert!(created[1].is_empty());
}
