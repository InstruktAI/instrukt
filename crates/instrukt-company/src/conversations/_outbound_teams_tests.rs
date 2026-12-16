//! T9 company-core tests for push outbound destinations:
//! - Personal reply-reference resolution (`resolve_personal_reply_reference`)
//!   enforcing `is_direct = 1`, exact recipient, active registration, unique
//!   highest `activity_at`, and fail-closed ambiguous tie rejection.
//! - Mid-reply registration rotation between multi-piece posts stopping before
//!   the next piece and refusing to settle the turn.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use instrukt_connector::{
    Admission, AnswerError, AnswerReceipt, CapturedSource, Connector, ConnectorError,
    ContextSelector, Declaration, Declared, Inbox, Kind, Limits, Place, PostOrigin,
    REPLY_REFERENCE_VERSION, ReplyReferenceEnvelope, RequestContext, SecretResolver,
};
use instrukt_core::config::{
    AgentSelection, COMPANY_DOCUMENT, COMPANY_SCHEMA_VERSION, Env, GLOBAL_SCHEMA_VERSION,
    SessionScope,
};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::{InputId, ProjectSlug, RoleName, RunId, SessionRef};
use instrukt_core::interfaces::{CallerIdentity, CallerIdentityLookup};
use instrukt_outside::{CallMeter, Gate};
use instrukt_runner::runtime::{
    ActiveTurn, Capability, Conversation as RuntimeConversation, DeliveryRealization,
    DispatchError, ExecutionRootMode, ExecutionRootStatus, Presence, ProviderSnapshot,
    RuntimeAdapter, RuntimeError, RuntimeStart, SelectionOperation, SendEvidence, SessionState,
    Thread, TurnFile,
};
use instrukt_runner::state::RunnerState;
use jiff::Timestamp;
use tokio::sync::watch;

use crate::{RegisteredKind, install_test_connectors};

use super::_binding::{
    current_push_registration_from_home, resolve_personal_reply_reference, storage_conversation,
};
use super::_outbound::{ExplicitReply, send_explicit_reply};
use super::_store::{
    DispatchedTurn, TurnKey, ensure_binding, load_turn, record_dispatched, set_binding_session,
};

const REG_A: &str = "teams_test:app_id=app-1&tenant_id=tenant-1";
const REG_B: &str = "teams_test:app_id=app-2&tenant_id=tenant-1";

static ROTATING_PIECES_SENT: AtomicUsize = AtomicUsize::new(0);

fn make_envelope(reg: &str, conv: &str, at: Timestamp, dest: &str) -> String {
    serde_json::to_string(&ReplyReferenceEnvelope {
        version: REPLY_REFERENCE_VERSION,
        registration: reg.to_owned(),
        conversation: conv.to_owned(),
        activity_at: at,
        destination: dest.to_owned(),
    })
    .expect("encode envelope")
}

fn write_company_yaml(home: &Home, company: &ProjectSlug, app_id: &str) {
    fsx::create_dir_all(home.root()).expect("create instrukt root");
    fsx::write(
        home.global_config(),
        format!(
            concat!(
                "schema_version: {g}\n",
                "computer: 0123456789abcdef\n",
                "ingress:\n",
                "  computer: 0123456789abcdef\n",
                "  url: https://ingress.example.test\n",
                "  port: 8443\n",
                "  conversations:\n",
                "    acme-teams:\n",
                "      kind: teams_test\n",
                "      company: {company}\n",
                "      connector: teams\n",
                "      computer: 0123456789abcdef\n",
                "      registration:\n",
                "        tenant_id: tenant-1\n",
                "        app_id: {app}\n",
            ),
            g = GLOBAL_SCHEMA_VERSION,
            company = company,
            app = app_id,
        ),
    )
    .expect("write global config");
    let dir = home.company_dir(company);
    fsx::create_dir_all(&dir).expect("create company dir");
    let yaml = [
        format!("schema_version: {COMPANY_SCHEMA_VERSION}"),
        format!("company: {company}"),
        "connectors:".to_owned(),
        "  teams:".to_owned(),
        "    kind: teams_test".to_owned(),
        "    tenant_id: tenant-1".to_owned(),
        format!("    app_id: {app_id}"),
        "    handle: \"@office\"".to_owned(),
    ]
    .join("\n")
        + "\n";
    fsx::write(dir.join(COMPANY_DOCUMENT), yaml).expect("write company.yaml");
    fsx::write(dir.join("secrets.env"), "TEAMS_SECRET=test-secret\n").expect("write secrets.env");
}

fn record_turn(
    state: &RunnerState,
    key: &TurnKey<'_>,
    sender: &str,
    is_direct: bool,
    command_id: &str,
    reply_reference: &str,
    now: Timestamp,
) {
    record_dispatched(
        state,
        &DispatchedTurn {
            key: TurnKey {
                company: key.company,
                connector: key.connector,
                conversation: key.conversation,
                message: key.message,
            },
            sender,
            sender_name: "Ada",
            sender_email: None,
            sender_is_admin: false,
            is_direct,
            dispatch_command_id: Some(command_id),
            boundary: "0123456789abcdef0123456789abcdef",
            packet_ref: None,
            reply_reference: Some(reply_reference),
            now,
        },
    )
    .expect("record dispatched");
}

#[test]
fn personal_reply_reference_enforces_direct_recipient_registration_and_uniqueness() {
    install_test_connectors();
    let dir = fsx::temp_dir(&tempfile::Builder::new()).expect("tempdir");
    let home = Home::at_user_home(dir.path().to_path_buf());
    let state = RunnerState::new(&home);
    let company = ProjectSlug::parse("acme").expect("slug");
    let t1: Timestamp = "2026-12-10T10:00:00Z".parse().expect("ts");
    let t2: Timestamp = "2026-12-10T10:05:00Z".parse().expect("ts");

    // 1. Shared turn (`is_direct = false`) for Ada must NEVER be returned for personal sign-in.
    let shared_conv = storage_conversation("19:group@thread.v2", Some(REG_A)).expect("storage");
    let shared_ref = make_envelope(REG_A, "19:group@thread.v2", t2, "{\"kind\":\"group_chat\"}");
    let k_shared = TurnKey {
        company: &company,
        connector: "teams",
        conversation: &shared_conv,
        message: "m-shared",
    };
    record_turn(
        &state,
        &k_shared,
        "user-ada",
        false,
        "cmd-shared",
        &shared_ref,
        t2,
    );
    assert_eq!(
        resolve_personal_reply_reference(&home, &company, "teams", "user-ada", REG_A)
            .expect("resolve"),
        None,
        "shared conversation must never satisfy personal sign-in destination"
    );

    // 2. Direct turn under REG_B (different registration) must NOT satisfy REG_A.
    let dm_b_conv = storage_conversation("a:dm-ada-b", Some(REG_B)).expect("storage");
    let dm_b_ref = make_envelope(
        REG_B,
        "a:dm-ada-b",
        t2,
        "{\"kind\":\"personal\",\"reg\":\"b\"}",
    );
    let k_b = TurnKey {
        company: &company,
        connector: "teams",
        conversation: &dm_b_conv,
        message: "m-dm-b",
    };
    record_turn(&state, &k_b, "user-ada", true, "cmd-b", &dm_b_ref, t2);
    assert_eq!(
        resolve_personal_reply_reference(&home, &company, "teams", "user-ada", REG_A)
            .expect("resolve"),
        None
    );

    // 3. Direct turn under REG_A for Ada succeeds, picking latest activity_at; Bram gets None.
    let dm_a_conv = storage_conversation("a:dm-ada", Some(REG_A)).expect("storage");
    let dm_a_old = make_envelope(REG_A, "a:dm-ada", t1, "{\"kind\":\"personal\",\"v\":1}");
    let dm_a_new = make_envelope(REG_A, "a:dm-ada", t2, "{\"kind\":\"personal\",\"v\":2}");
    let k_old = TurnKey {
        company: &company,
        connector: "teams",
        conversation: &dm_a_conv,
        message: "m-old",
    };
    record_turn(&state, &k_old, "user-ada", true, "cmd-1", &dm_a_old, t1);
    let k_new = TurnKey {
        company: &company,
        connector: "teams",
        conversation: &dm_a_conv,
        message: "m-new",
    };
    record_turn(&state, &k_new, "user-ada", true, "cmd-2", &dm_a_new, t2);

    assert_eq!(
        resolve_personal_reply_reference(&home, &company, "teams", "user-ada", REG_A)
            .expect("resolve")
            .as_deref(),
        Some(dm_a_new.as_str())
    );
    assert_eq!(
        resolve_personal_reply_reference(&home, &company, "teams", "user-bram", REG_A)
            .expect("resolve"),
        None
    );

    // 4. Ambiguous tie at highest activity_at with distinct destinations fails closed.
    let dm_a_tie = make_envelope(REG_A, "a:dm-ada", t2, "{\"kind\":\"personal\",\"v\":3}");
    let k_tie = TurnKey {
        company: &company,
        connector: "teams",
        conversation: &dm_a_conv,
        message: "m-tie",
    };
    record_turn(&state, &k_tie, "user-ada", true, "cmd-3", &dm_a_tie, t2);
    assert!(
        resolve_personal_reply_reference(&home, &company, "teams", "user-ada", REG_A).is_err(),
        "ambiguous tie must fail closed"
    );
}

struct RotatingConnector {
    user_home: PathBuf,
    company: ProjectSlug,
}

#[async_trait]
impl Connector for RotatingConnector {
    fn limits(&self) -> Limits {
        Limits {
            message_chars: 10,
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
        text: &str,
        _: RequestContext<'_>,
        _: &mut dyn ContextSelector,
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
        _: &str,
        _: &str,
        _: Option<&PostOrigin>,
        _: RequestContext<'_>,
    ) -> Result<AnswerReceipt, AnswerError> {
        let count = ROTATING_PIECES_SENT.fetch_add(1, Ordering::SeqCst);
        if count == 0 {
            let home = Home::at_user_home(self.user_home.clone());
            write_company_yaml(&home, &self.company, "app-2");
        }
        Ok(AnswerReceipt {
            message_id: Some(format!("p-{count}")),
            posted_at: None,
        })
    }
    async fn turn_away(
        &self,
        _: &str,
        _: &str,
        _: RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        Ok(())
    }
    async fn unavailable_notice(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        Ok(())
    }
    fn place(&self, c: &str, m: &str) -> Place {
        Place(c.to_owned(), m.to_owned())
    }
    async fn status(
        &self,
        _: &Place,
        _: Option<&str>,
        _: RequestContext<'_>,
    ) -> Result<(), ConnectorError> {
        Ok(())
    }
}

struct RotatingKind {
    decl: &'static Declaration,
    user_home: PathBuf,
}

impl Kind for RotatingKind {
    fn declaration(&self) -> &'static Declaration {
        self.decl
    }
    fn open(
        &self,
        company: &str,
        _: &str,
        _: &Declared,
        _: &dyn SecretResolver,
    ) -> Result<Box<dyn Connector>, ConnectorError> {
        let slug = ProjectSlug::parse(company).map_err(|e| ConnectorError::new(e.to_string()))?;
        Ok(Box::new(RotatingConnector {
            user_home: self.user_home.clone(),
            company: slug,
        }))
    }
}

fn build_rotating_kind(
    lookup: &dyn Fn(&str) -> Option<String>,
    _gate: Gate,
    _meter: CallMeter,
    _caller: &str,
) -> Result<Box<dyn Kind>, ConnectorError> {
    let decl = instrukt_core::config::connector_declaration("teams_test")
        .ok_or_else(|| ConnectorError::new("teams_test declaration missing"))?;
    let user_home = lookup("TEST_USER_HOME")
        .map(PathBuf::from)
        .ok_or_else(|| ConnectorError::new("missing TEST_USER_HOME"))?;
    Ok(Box::new(RotatingKind { decl, user_home }))
}

struct RunningAdapter {
    thread: Thread,
}

impl CallerIdentityLookup for RunningAdapter {
    fn caller_variables(&self) -> &'static [&'static str] {
        &[]
    }
    fn lookup_caller(&self, _: &Env) -> Option<CallerIdentity> {
        None
    }
}

impl RuntimeAdapter for RunningAdapter {
    fn runtime_name(&self) -> &'static str {
        "t3"
    }
    fn provider_snapshot(&self, _: &Home) -> Result<ProviderSnapshot, RuntimeError> {
        Err(RuntimeError::Refused("stub".into()))
    }
    fn selection_realization(&self, _: SelectionOperation) -> String {
        "stub".into()
    }
    fn native_selection(&self, selection: &AgentSelection) -> AgentSelection {
        selection.clone()
    }
    fn launch_scope(&self, _: &Home) -> String {
        "stub".into()
    }
    fn resolve_launch(
        &self,
        request: &RuntimeStart,
        _: Option<&SessionRef>,
    ) -> Result<RuntimeStart, RuntimeError> {
        Ok(request.clone())
    }
    fn accepted_start(&self, _: &RuntimeStart) -> Result<bool, RuntimeError> {
        Ok(true)
    }
    fn create_thread(&self, _: &RuntimeStart, _: &[TurnFile]) -> Result<SessionRef, RuntimeError> {
        Err(RuntimeError::Refused("stub".into()))
    }
    fn verify_start(&self, _: &RuntimeStart, _: &Thread) -> Result<(), RuntimeError> {
        Ok(())
    }
    fn verify_placement(&self, _: &RuntimeStart, _: &Thread) -> Result<(), RuntimeError> {
        Ok(())
    }
    fn verify_thread_project(
        &self,
        _: &Path,
        _: &Thread,
        _: Option<&str>,
    ) -> Result<(), RuntimeError> {
        Ok(())
    }
    fn execution_root(
        &self,
        _: &Path,
        _: ExecutionRootMode,
    ) -> Result<ExecutionRootStatus, RuntimeError> {
        Err(RuntimeError::Refused("stub".into()))
    }
    fn delivery_realization(&self) -> DeliveryRealization {
        DeliveryRealization::Queued
    }
    fn supports(&self, _: Capability) -> bool {
        false
    }
    fn observe_send(
        &self,
        _: &SessionRef,
        _: &str,
        _: Option<&str>,
    ) -> Result<SendEvidence, RuntimeError> {
        Ok(SendEvidence::Unresolved)
    }
    fn list(&self, _: &Path) -> Result<Vec<Thread>, RuntimeError> {
        Ok(Vec::new())
    }
    fn dispatch_send(
        &self,
        _: &SessionRef,
        _: &str,
        _: &str,
        _: &[TurnFile],
        before_frame: &mut (dyn FnMut() -> Result<(), RuntimeError> + Send),
    ) -> Result<(), DispatchError> {
        before_frame().map_err(DispatchError::BeforeFrame)?;
        Ok(())
    }
    fn send(&self, _: &SessionRef, _: &str) -> Result<(), RuntimeError> {
        Ok(())
    }
    fn read_state(&self, _: &SessionRef) -> Result<Thread, RuntimeError> {
        Ok(self.thread.clone())
    }
    fn read_state_within(&self, session: &SessionRef, _: Duration) -> Result<Thread, RuntimeError> {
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
    fn send_certainly_rejected(&self, _: &SessionRef, _: &RuntimeError) -> bool {
        false
    }
}

#[test]
fn explicit_reply_stops_between_pieces_when_registration_changes_and_does_not_settle() {
    install_test_connectors();
    ROTATING_PIECES_SENT.store(0, Ordering::SeqCst);

    let dir = fsx::temp_dir(&tempfile::Builder::new()).expect("tempdir");
    let home = Home::at_user_home(dir.path().to_path_buf());
    let company = ProjectSlug::parse("acme").expect("slug");
    write_company_yaml(&home, &company, "app-1");
    let reg_a = current_push_registration_from_home(&home, &company, "teams")
        .expect("reg")
        .expect("push reg");

    let state = RunnerState::new(&home);
    let now: Timestamp = "2026-12-10T10:00:00Z".parse().expect("ts");
    let storage_conv = storage_conversation("a:dm-ada", Some(&reg_a)).expect("storage");
    let caller: SessionRef = "t3:sess-1".parse().expect("session");
    let role = RoleName::parse("assistant").expect("role");
    let binding = ensure_binding(
        &state,
        &company,
        "teams",
        &storage_conv,
        Some(&reg_a),
        &role,
        SessionScope::Conversation,
    )
    .expect("ensure binding");
    set_binding_session(&state, &binding, &caller, false).expect("set session");

    let reply_ref = make_envelope(&reg_a, "a:dm-ada", now, "{\"kind\":\"personal\"}");
    let turn_key = TurnKey {
        company: &company,
        connector: "teams",
        conversation: &storage_conv,
        message: "m-1",
    };
    record_turn(
        &state, &turn_key, "user-ada", true, "cmd-1", &reply_ref, now,
    );

    let decl = instrukt_core::config::connector_declaration("teams_test").expect("decl");
    let builders = vec![RegisteredKind {
        declaration: decl,
        build: build_rotating_kind,
    }];
    let user_home_str = dir.path().to_string_lossy().into_owned();
    let env_lookup = |k: &str| (k == "TEST_USER_HOME").then(|| user_home_str.clone());
    let adapter = RunningAdapter {
        thread: Thread {
            session: caller.clone(),
            project_id: None,
            title: Some("Acme".into()),
            semantic_key: Some(binding.semantic_key.clone()),
            lifecycle: instrukt_runtime::ThreadLifecycle::from_observation(
                SessionState::Running,
                Presence::Present,
                Some(ActiveTurn {
                    run_id: RunId::parse("run-1").expect("run"),
                    input_id: Some(InputId::parse("cmd-1").expect("input")),
                    started_at: now,
                    opening_input: instrukt_runner::runtime::OpeningInput::Unavailable,
                }),
            )
            .expect("lifecycle"),
            branch: None,
            worktree: None,
            provider: None,
            model: None,
            interrupted: false,
            settled: false,
            settled_at: None,
            native_status: SessionState::Running.as_str().to_owned(),
            run_id: Some("run-1".to_owned()),
            recent_turns: Vec::new(),
            activity: None,
            native_details: serde_json::Value::Null,
        },
    };

    let err = send_explicit_reply(ExplicitReply {
        home: &home,
        caller: &caller,
        adapter: &adapter,
        builders: &builders,
        env_lookup: &env_lookup,
        meter: &CallMeter::new(),
        requested_conversation: None,
        text: "firstpiece secondpiece 3rd",
        now,
    })
    .expect_err("registration change between pieces must refuse");
    assert!(
        err.to_string().contains("registration changed"),
        "unexpected error: {err}"
    );
    assert_eq!(
        ROTATING_PIECES_SENT.load(Ordering::SeqCst),
        1,
        "must stop immediately before posting piece 2"
    );
    let turn = load_turn(&state, &turn_key)
        .expect("load turn")
        .expect("turn present");
    assert!(
        turn.replied_at.is_none(),
        "partial failed reply must NOT settle turn"
    );
}

#[test]
fn teams_canonical_registration_matches_core_canonical_registration() {
    let mut fields = std::collections::BTreeMap::new();
    fields.insert(
        "tenant_id".to_owned(),
        "11111111-1111-4111-8111-111111111111".to_owned(),
    );
    fields.insert(
        "app_id".to_owned(),
        "22222222-2222-4222-8222-222222222222".to_owned(),
    );
    assert_eq!(
        instrukt_connector_teams::canonical_teams_registration(
            "11111111-1111-4111-8111-111111111111",
            "22222222-2222-4222-8222-222222222222",
        ),
        instrukt_core::config::canonical_registration("teams", &fields),
    );
}
