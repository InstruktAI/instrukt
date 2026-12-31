use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use super::_availability::curated_status;
use super::_cold_history::{membership, packet_for};
use super::_delivery::{opening_procedure, opening_procedure_for_role};
use super::_ephemeral::EphemeralTracker;
use super::_store::{
    AttemptStatus, DispatchedTurn, MAX_SETTLED_TURNS_PER_BINDING, TurnKey, TurnRecord,
    binding_key_for, claim_edit, ensure_binding, mark_replied, mark_retry_pending, mark_settled,
    prune_settled_turns, record_dispatched, set_binding_request, set_binding_session,
    settle_declined_edit, turn_exists, turn_may_be_pruned,
};
use super::_turns::{TurnObservation, UNOBSERVED_SENT_GRACE, classify_turn};
use super::{
    ConnectionState, ConversationError, NOTICE_AFTER, Notice, NoticeStep, SpeakerError,
    effective_since, split,
};
use instrukt_connector::{RefusalReason, Status};
use instrukt_core::config::{
    AgentSelection, Agents, COMPANY_AGENT_ROLE, Env, SHIPPED_AGENTS, SessionScope,
};
use instrukt_core::home::Home;
use instrukt_core::ids::{InputId, ProjectSlug, RoleName, RunId, SessionRef};
use instrukt_core::interfaces::{CallerIdentity, CallerIdentityLookup};
use instrukt_runner::interfaces::Membership;
use instrukt_runner::runtime::{
    ActiveTurn, Capability, DeliveryRealization, DispatchError, ExecutionRootMode,
    ExecutionRootStatus, ObservedTurn, OpeningInput, OpeningText, Presence, ProviderSnapshot,
    RuntimeAdapter, RuntimeError, RuntimeStart, SelectionOperation, SendEvidence, SessionState,
    Thread, TurnState, TypedInput,
};
use instrukt_runner::state::RunnerState;
use jiff::{SignedDuration, Timestamp};

struct StubAdapter {
    thread: Option<Mutex<Result<Thread, RuntimeError>>>,
    accepted_start: bool,
    supports: bool,
    resolve_project_id: Option<String>,
    fail_first_create: Mutex<bool>,
    fail_verify_start: bool,
    presence: Mutex<(Presence, SessionState)>,
    created_titles: Mutex<Vec<String>>,
    created_files: Mutex<Vec<Vec<instrukt_runner::runtime::TurnFile>>>,
    dispatched_files: Mutex<Vec<Vec<instrukt_runner::runtime::TurnFile>>>,
    next_session: Mutex<Option<SessionRef>>,
}

impl StubAdapter {
    fn base() -> Self {
        Self {
            thread: None,
            accepted_start: true,
            supports: false,
            resolve_project_id: None,
            fail_first_create: Mutex::new(false),
            fail_verify_start: false,
            presence: Mutex::new((Presence::Present, SessionState::InputReady)),
            created_titles: Mutex::new(Vec::new()),
            created_files: Mutex::new(Vec::new()),
            dispatched_files: Mutex::new(Vec::new()),
            next_session: Mutex::new(None),
        }
    }

    fn with_thread(thread: Thread) -> Self {
        Self {
            thread: Some(Mutex::new(Ok(thread))),
            ..Self::base()
        }
    }

    fn with_error(error: RuntimeError) -> Self {
        Self {
            thread: Some(Mutex::new(Err(error))),
            ..Self::base()
        }
    }

    fn recording(fail_first_create: bool) -> Self {
        Self {
            accepted_start: false,
            supports: true,
            resolve_project_id: Some("proj-1".into()),
            fail_first_create: Mutex::new(fail_first_create),
            ..Self::base()
        }
    }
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
        let mut out = request.clone();
        if let Some(project_id) = &self.resolve_project_id
            && let Some(n) = out.native_launch.as_mut()
        {
            n.project_id = project_id.clone();
        }
        Ok(out)
    }
    fn accepted_start(&self, _request: &RuntimeStart) -> Result<bool, RuntimeError> {
        Ok(self.accepted_start)
    }
    fn create_thread(
        &self,
        request: &RuntimeStart,
        files: &[instrukt_runner::runtime::TurnFile],
    ) -> Result<SessionRef, RuntimeError> {
        if self.thread.is_some() {
            return Err(RuntimeError::Refused("stub".into()));
        }
        self.created_titles
            .lock()
            .unwrap()
            .push(request.title.clone());
        self.created_files.lock().unwrap().push(files.to_vec());
        let mut fail = self.fail_first_create.lock().unwrap();
        if *fail {
            *fail = false;
            return Err(RuntimeError::Unavailable {
                cause: instrukt_runner::runtime::NativeCause::Unrecognized,
            });
        }
        let session = SessionRef::parse(&format!(
            "t3:{}",
            request.native_launch.as_ref().unwrap().thread_id
        ))
        .unwrap();
        *self.next_session.lock().unwrap() = Some(session.clone());
        Ok(session)
    }
    fn verify_start(&self, _request: &RuntimeStart, _thread: &Thread) -> Result<(), RuntimeError> {
        if self.fail_verify_start {
            return Err(RuntimeError::Unavailable {
                cause: instrukt_runner::runtime::NativeCause::Unrecognized,
            });
        }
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
        match &self.resolve_project_id {
            Some(project_id) => Ok(ExecutionRootStatus {
                project_id: Some(project_id.clone()),
                created: false,
            }),
            None => Err(RuntimeError::Refused("stub".into())),
        }
    }
    fn delivery_realization(&self) -> DeliveryRealization {
        DeliveryRealization::Queued
    }
    fn supports(&self, _capability: Capability) -> bool {
        self.supports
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
        files: &[instrukt_runner::runtime::TurnFile],
        before_frame: &mut (dyn FnMut() -> Result<(), RuntimeError> + Send),
    ) -> Result<(), DispatchError> {
        self.dispatched_files.lock().unwrap().push(files.to_vec());
        before_frame().map_err(DispatchError::BeforeFrame)?;
        Ok(())
    }
    fn send(&self, _session: &SessionRef, _text: &str) -> Result<(), RuntimeError> {
        Ok(())
    }
    fn read_state(&self, session: &SessionRef) -> Result<Thread, RuntimeError> {
        if let Some(fixed) = &self.thread {
            return fixed
                .lock()
                .unwrap()
                .as_ref()
                .cloned()
                .map_err(|err| RuntimeError::Refused(err.to_string()));
        }
        let is_next = self
            .next_session
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|s| s == session);
        let (presence, state) = if is_next {
            (Presence::Present, SessionState::Running)
        } else {
            *self.presence.lock().unwrap()
        };
        Ok(Thread {
            session: session.clone(),
            project_id: self.resolve_project_id.clone(),
            title: Some("Acme".into()),
            lifecycle: instrukt_runtime::ThreadLifecycle::from_observation(state, presence, None)
                .unwrap(),
            branch: None,
            worktree: None,
            provider: None,
            model: None,
            interrupted: false,
            settled: false,
            settled_at: None,
            native_status: state.as_str().to_owned(),
            run_id: None,
            recent_turns: Vec::new(),
            activity: None,
        })
    }
    fn read_state_within(
        &self,
        session: &SessionRef,
        _timeout: Duration,
    ) -> Result<Thread, RuntimeError> {
        self.read_state(session)
    }
    fn send_certainly_rejected(&self, _session: &SessionRef, error: &RuntimeError) -> bool {
        matches!(error, RuntimeError::CommandPreviouslyRejected { .. })
    }
}

fn stub_thread(session: &SessionRef, state: SessionState) -> Thread {
    Thread {
        session: session.clone(),
        project_id: None,
        title: Some("Acme".into()),
        lifecycle: instrukt_runtime::ThreadLifecycle::from_observation(
            state,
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
        native_status: state.as_str().to_owned(),
        run_id: None,
        recent_turns: Vec::new(),
        activity: None,
    }
}

fn sample_turn(dispatch_id: &str, replied_at: Option<Timestamp>) -> TurnRecord {
    let t0: Timestamp = "2026-11-20T10:00:00Z".parse().unwrap();
    TurnRecord {
        sender_name: Some("Ada".into()),
        sender_email: Some("ada@acme.example".into()),
        sender_is_admin: true,
        attempt_status: AttemptStatus::Dispatched,
        dispatch_command_id: Some(dispatch_id.into()),
        observed_run_id: None,
        boundary: Some("0123456789abcdef0123456789abcdef".into()),
        voice_echo_attempted_at: None,
        replied_at,
        edited_at: None,
        edit_feedback_at: None,
        channel: None,
        updated_at: t0,
    }
}

#[test]
fn answered_turn_contributes_no_curated_status_while_still_dispatched() {
    let mut turn = sample_turn("dispatch", None);
    let progress = || "Finishing the checks".to_owned();
    assert!(matches!(
        curated_status(progress(), Some(&turn)),
        Some(Status::Update(_))
    ));

    turn.replied_at = Some(turn.updated_at + SignedDuration::from_secs(1));
    assert!(curated_status(progress(), Some(&turn)).is_none());
}

#[test]
fn a_messages_interval_is_its_own_or_the_shared_failure_from_its_admission() {
    let at = |text: &str| Some(text.parse::<Timestamp>().unwrap());
    let admitted = "2026-11-19T10:00:00Z".parse::<Timestamp>().unwrap();
    assert_eq!(effective_since(None, admitted, None), None);
    assert_eq!(
        effective_since(at("2026-11-19T10:05:00Z"), admitted, None),
        at("2026-11-19T10:05:00Z")
    );
    assert_eq!(
        effective_since(None, admitted, at("2026-11-19T09:00:00Z")),
        at("2026-11-19T10:00:00Z")
    );
    assert_eq!(
        effective_since(None, admitted, at("2026-11-19T10:02:00Z")),
        at("2026-11-19T10:02:00Z")
    );
    assert_eq!(
        effective_since(
            at("2026-11-19T10:01:00Z"),
            admitted,
            at("2026-11-19T10:02:00Z")
        ),
        at("2026-11-19T10:01:00Z")
    );
}

fn declared(pending: bool) -> instrukt_core::index::GlobalIndex {
    let delivered_by = if pending {
        "  delivered_by: [draft-it]\n"
    } else {
        ""
    };
    serde_yaml_ng::from_str(&format!(
        "schema_version: 3\nsnippets:\n- id: company/procedure/assistance\n  description: Assist.\n  type: procedure\n  scope: global\n  domain: company\n  path: company/procedure/assistance.md\n  source_project: demo\n  role: company-agent\n{delivered_by}"
    ))
    .unwrap()
}

#[test]
fn a_conversation_starts_only_from_a_delivered_procedure_declaring_its_role() {
    let delivered = declared(false);
    let found = opening_procedure(
        COMPANY_AGENT_ROLE,
        delivered
            .procedures_declaring(&RoleName::parse(COMPANY_AGENT_ROLE).unwrap())
            .into_iter()
            .next(),
    );
    assert_eq!(found.unwrap(), &delivered.snippets[0]);
    let pending = declared(true);
    let refused = opening_procedure(
        COMPANY_AGENT_ROLE,
        pending
            .procedures_declaring(&RoleName::parse(COMPANY_AGENT_ROLE).unwrap())
            .into_iter()
            .next(),
    );
    assert!(
        matches!(
            refused,
            Err(ConversationError::NoProcedure { ref role }) if role == "company-agent"
        ),
        "{refused:?}"
    );
    assert!(matches!(
        opening_procedure(COMPANY_AGENT_ROLE, None),
        Err(ConversationError::NoProcedure { ref role }) if role == "company-agent"
    ));
}

#[test]
fn a_technical_coordinator_connector_opens_from_its_own_procedure_not_company_assistance() {
    let project = ProjectSlug::parse("instrukt").unwrap();
    let corpus = instrukt_core::docs::Corpus::from_sources(
        Some(project.clone()),
        None,
        [
            instrukt_core::docs::SourceFile {
                path: "docs/domain/company/procedure/assistance.md".to_owned(),
                text: include_str!("../../../../docs/domain/company/procedure/assistance.md")
                    .to_owned(),
            },
            instrukt_core::docs::SourceFile {
                path: "docs/domain/general/procedure/technical-coordinator.md".to_owned(),
                text: include_str!(
                    "../../../../docs/domain/general/procedure/technical-coordinator.md"
                )
                .to_owned(),
            },
        ],
    );
    let snippets = corpus
        .snippets()
        .iter()
        .map(|snippet| {
            let current = snippet.current();
            let front = current.frontmatter();
            instrukt_core::index::IndexEntry {
                id: snippet.id().clone(),
                description: front.description.clone().unwrap_or_default(),
                taxonomy: snippet.taxonomy().dir().to_owned(),
                scope: instrukt_core::index::IndexScope::Global,
                domain: snippet.domain().to_string(),
                path: current.path().to_path_buf(),
                source_project: project.clone(),
                visibility: None,
                delivered_by: Vec::new(),
                superseded_by: Vec::new(),
                activation_trigger: front.entry.activation_trigger.clone(),
                role: front.entry.role.clone(),
                subscriptions: Vec::new(),
                subscription_home: None,
                subscription_identity: Default::default(),
                subscription_attendance: Default::default(),
                required_reads: Vec::new(),
                parameters: Vec::new(),
                interruptible: false,
                default_schedule: None,
                default_catch_up: None,
                default_subscriptions: Vec::new(),
                jail: None,
                content_sha256: None,
                compressed_source_sha256: None,
                compressed_content_sha256: None,
            }
        })
        .collect();
    let index = instrukt_core::index::GlobalIndex {
        schema_version: 3,
        snippets,
    };
    let agents = Agents::parse(SHIPPED_AGENTS).unwrap();
    let opened = opening_procedure_for_role(
        &index,
        &RoleName::parse("technical-coordinator").unwrap(),
        &agents,
    )
    .unwrap();
    let expected =
        instrukt_core::ids::SnippetId::parse("general/procedure/technical-coordinator").unwrap();
    assert_eq!(opened.id, expected);
}

fn cut(text: &str, limit: usize) -> (Vec<usize>, bool) {
    let parts = split(text, limit);
    let counts = parts.iter().map(|part| part.chars().count()).collect();
    (counts, parts.concat() == text)
}

#[test]
fn a_part_ends_after_the_last_line_break_in_its_second_half() {
    let text = format!("{}\n{}\n{}", "a".repeat(22), "b".repeat(5), "c".repeat(30));
    assert_eq!(cut(&text, 40), (vec![29, 30], true));
}

#[test]
fn a_line_break_in_the_first_half_does_not_end_a_part() {
    let text = format!("{}\n{}", "a".repeat(10), "b".repeat(50));
    assert_eq!(cut(&text, 40), (vec![40, 21], true));
}

#[test]
fn the_remainder_is_the_last_part_and_no_empty_part_follows() {
    assert_eq!(cut(&"a".repeat(41), 40), (vec![40, 1], true));
    assert_eq!(cut(&"a".repeat(80), 40), (vec![40, 40], true));
    assert_eq!(
        cut(&format!("{}\n  ", "a".repeat(39)), 40),
        (vec![40, 2], true)
    );
    assert_eq!(cut(&"a".repeat(5), 40), (vec![5], true));
    assert_eq!(cut("", 40), (vec![], true));
}

#[test]
fn the_limit_counts_characters_not_bytes() {
    assert_eq!(cut(&"é".repeat(41), 40), (vec![40, 1], true));
}

fn dummy_runtime_start(key: &str, thread_id: &str, command_id: &str) -> RuntimeStart {
    RuntimeStart {
        place: None,
        selection: None,
        selection_evidence: None,
        checkout: std::path::PathBuf::from("/tmp/acme"),
        title: "Acme".into(),
        key: key.into(),
        brief: "[Instrukt Assignment]\nAssist.\n[/Instrukt Assignment]".into(),
        worktree: None,
        launch_modes: None,
        native_launch: Some(instrukt_runner::runtime::NativeLaunch {
            project_id: "proj-1".into(),
            thread_id: thread_id.into(),
            command_id: command_id.into(),
            existing_worktree: None,
        }),
        candidates: Some(
            Agents::parse(SHIPPED_AGENTS)
                .unwrap()
                .select(Some(COMPANY_AGENT_ROLE), None)
                .unwrap(),
        ),
    }
}

fn bound_before_start(session: &SessionRef) -> (tempfile::TempDir, Home) {
    turn_file_flow::install_test_runtimes();
    let root = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
    let home = Home::at_user_home(root.path().to_path_buf());
    let state = RunnerState::new(&home);
    let acme = ProjectSlug::parse("acme").unwrap();
    let role = RoleName::parse(COMPANY_AGENT_ROLE).unwrap();
    let binding = ensure_binding(
        &state,
        &acme,
        "slack",
        "C1",
        None,
        &role,
        SessionScope::Conversation,
    )
    .unwrap();
    let mut adapter = StubAdapter::recording(false);
    adapter.fail_verify_start = true;
    let request = dummy_runtime_start(&binding.semantic_key, session.id.as_str(), "cmd-open");
    let invocation =
        instrukt_runner::keyed::RuntimeInvocation::acquire(&home, Duration::from_secs(5)).unwrap();
    let err = instrukt_runner::keyed::start(
        &adapter,
        &instrukt_runner::runtime::RuntimeAssignment {
            bindings: None,
            invocation: &invocation,
            project: Some("acme"),
            request: &request,
            existing_worktree: None,
            turn_files: &[],
            now: "2026-11-20T10:00:00Z".parse().unwrap(),
        },
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            instrukt_runner::sessions::SessionsError::Runtime(RuntimeError::Unavailable { .. })
        ),
        "expected verify_start unavailable refusal so binding stays unaccepted, got: {err:?}"
    );
    (root, home)
}

#[test]
fn a_conversation_session_is_recognised_from_its_binding_before_it_starts() {
    let session: SessionRef = "t3:thread-before-start".parse().unwrap();
    let (_root, home) = bound_before_start(&session);
    let acme = ProjectSlug::parse("acme").unwrap();
    let assignment = super::conversation_assignment(
        &home,
        &instrukt_core::state_db::StateRead::open_as_found(&home)
            .unwrap()
            .unwrap(),
        &session,
    )
    .unwrap()
    .expect("the bound session is the conversation's");
    assert_eq!(assignment.company, Some(acme.clone()));
    assert_eq!(assignment.role.as_str(), COMPANY_AGENT_ROLE);
    assert!(
        super::conversation_binding(&home, &session)
            .unwrap()
            .is_none()
    );
    let adapter = StubAdapter::with_thread(stub_thread(&session, SessionState::Running));
    let err = super::speaker(&home, &session, &adapter).unwrap_err();
    assert!(matches!(err, SpeakerError::Unbound { ref company } if company == acme.as_str()));
    assert!(err.is_retryable());
}

#[test]
fn a_session_no_binding_names_is_no_conversations() {
    let (_root, home) = bound_before_start(&"t3:thread-before-start".parse().unwrap());
    let other: SessionRef = "t3:someone-else".parse().unwrap();
    assert!(
        super::conversation_assignment(
            &home,
            &instrukt_core::state_db::StateRead::open_as_found(&home)
                .unwrap()
                .unwrap(),
            &other,
        )
        .unwrap()
        .is_none()
    );
    let adapter = StubAdapter::with_thread(stub_thread(&other, SessionState::Running));
    assert!(matches!(super::speaker(&home, &other, &adapter), Ok(None)));
}

#[test]
fn speaker_enforces_three_outcomes_and_fail_closed_packet_ref_matching() {
    turn_file_flow::install_test_runtimes();
    let active_session: SessionRef = "t3:thread-active".parse().unwrap();
    let retired_session: SessionRef = "t3:thread-retired".parse().unwrap();
    let root = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
    let home = Home::at_user_home(root.path().to_path_buf());
    let now: Timestamp = "2026-11-20T10:00:05Z".parse().unwrap();
    let boundary = "0123456789abcdef0123456789abcdef";
    let real_frame = super::envelopes::member(&super::envelopes::MemberEnvelope {
        connector: "slack",
        conversation: "C1",
        member: "Ada",
        email: Some("ada@acme.example"),
        is_admin: true,
        is_direct: true,
        message: None,
        at: Some(now),
        token: boundary,
        text: "real question",
    });
    let real_packet = packet_for(&real_frame, boundary).unwrap();

    let state = RunnerState::new(&home);
    let acme = ProjectSlug::parse("acme").unwrap();
    let role = RoleName::parse(COMPANY_AGENT_ROLE).unwrap();
    let binding = ensure_binding(
        &state,
        &acme,
        "slack",
        "C1",
        None,
        &role,
        SessionScope::Conversation,
    )
    .unwrap();
    let start_adapter = StubAdapter::recording(false);
    let retired_req = dummy_runtime_start(
        &binding.semantic_key,
        retired_session.id.as_str(),
        "cmd-gen1",
    );
    let invocation =
        instrukt_runner::keyed::RuntimeInvocation::acquire(&home, Duration::from_secs(5)).unwrap();
    instrukt_runner::keyed::start(
        &start_adapter,
        &instrukt_runner::runtime::RuntimeAssignment {
            bindings: None,
            invocation: &invocation,
            project: Some("acme"),
            request: &retired_req,
            existing_worktree: None,
            turn_files: &[],
            now,
        },
    )
    .unwrap();
    *start_adapter.next_session.lock().unwrap() = None;
    *start_adapter.presence.lock().unwrap() = (Presence::Absent, SessionState::Gone);
    let active_req = dummy_runtime_start(
        &binding.semantic_key,
        active_session.id.as_str(),
        "cmd-gen2",
    );
    instrukt_runner::keyed::succeed(
        &start_adapter,
        &instrukt_runner::runtime::FollowupAssignment {
            bindings: None,
            invocation: &invocation,
            project: Some("acme"),
            session: &retired_session,
            request: &active_req,
            original_request: Some(&retired_req),
            worktree_path: None,
            now,
        },
    )
    .unwrap();
    set_binding_session(&state, &binding, &active_session).unwrap();
    record_dispatched(
        &state,
        &DispatchedTurn {
            key: TurnKey {
                company: &acme,
                connector: "slack",
                conversation: "C1",
                message: "m1",
            },
            sender: "U1",
            sender_name: "Ada",
            sender_email: Some("ada@acme.example"),
            sender_is_admin: true,
            is_direct: true,
            dispatch_command_id: Some("cmd-1"),
            boundary,
            packet_ref: Some(real_packet.as_str()),
            reply_reference: None,
            channel: None,
            gives: None,
            now: "2026-11-20T10:00:00Z".parse().unwrap(),
        },
    )
    .unwrap();

    // Retired generation fails closed deterministically.
    let retired_adapter =
        StubAdapter::with_thread(stub_thread(&retired_session, SessionState::Running));
    let retired_err = super::speaker(&home, &retired_session, &retired_adapter).unwrap_err();
    assert!(
        matches!(retired_err, SpeakerError::RetiredGeneration { ref company } if company == "acme")
    );
    assert!(!retired_err.is_retryable());

    // Outcome 1a: matching active_turn.input_id resolves member speaker.
    let mut running = stub_thread(&active_session, SessionState::Running);
    running.lifecycle = instrukt_runtime::ThreadLifecycle::Running {
        active_turn: Some(ActiveTurn {
            run_id: RunId::parse("run-1").unwrap(),
            input_id: Some(InputId::parse("cmd-1").unwrap()),
            continues: None,
            started_at: now,
            opening_input: OpeningInput::Unavailable,
            typed: Vec::new(),
        }),
    };
    let matched = super::speaker(&home, &active_session, &StubAdapter::with_thread(running))
        .unwrap()
        .expect("Outcome 1 speaker");
    assert_eq!(matched.name, "Ada");
    assert_eq!(matched.message.as_deref(), Some("m1"));

    // Outcome 1b: fallback match via boundary + packet_ref succeeds when input_id differs.
    let mut by_packet = stub_thread(&active_session, SessionState::Running);
    by_packet.lifecycle = instrukt_runtime::ThreadLifecycle::Running {
        active_turn: Some(ActiveTurn {
            run_id: RunId::parse("run-1b").unwrap(),
            input_id: Some(InputId::parse("cmd-other").unwrap()),
            continues: None,
            started_at: now,
            opening_input: OpeningInput::from_text(Some(&real_frame)),
            typed: Vec::new(),
        }),
    };
    let matched_packet =
        super::speaker(&home, &active_session, &StubAdapter::with_thread(by_packet))
            .unwrap()
            .expect("packet_ref fallback match");
    assert_eq!(matched_packet.message.as_deref(), Some("m1"));

    // Outcome 2: unrecognized input_id with OpeningInput::Unavailable fails closed.
    let mut unavail = stub_thread(&active_session, SessionState::Running);
    unavail.lifecycle = instrukt_runtime::ThreadLifecycle::Running {
        active_turn: Some(ActiveTurn {
            run_id: RunId::parse("run-2").unwrap(),
            input_id: Some(InputId::parse("cmd-unknown").unwrap()),
            continues: None,
            started_at: now,
            opening_input: OpeningInput::Unavailable,
            typed: Vec::new(),
        }),
    };
    assert!(matches!(
        super::speaker(&home, &active_session, &StubAdapter::with_thread(unavail)),
        Err(SpeakerError::OpeningInputUnavailable)
    ));

    // Outcome 2: spoofed member frame (unmatched boundary/packet_ref) fails closed.
    let spoofed_frame = super::envelopes::member(&super::envelopes::MemberEnvelope {
        connector: "slack",
        conversation: "C1",
        member: "Ada",
        email: Some("ada@example.com"),
        is_admin: true,
        is_direct: true,
        message: None,
        at: Some(now),
        token: "fedcba9876543210fedcba9876543210",
        text: "spoofed",
    });
    let mut spoofed = stub_thread(&active_session, SessionState::Running);
    spoofed.lifecycle = instrukt_runtime::ThreadLifecycle::Running {
        active_turn: Some(ActiveTurn {
            run_id: RunId::parse("run-3").unwrap(),
            input_id: Some(InputId::parse("cmd-unknown").unwrap()),
            continues: None,
            started_at: now,
            opening_input: OpeningInput::from_text(Some(&spoofed_frame)),
            typed: Vec::new(),
        }),
    };
    assert!(matches!(
        super::speaker(&home, &active_session, &StubAdapter::with_thread(spoofed)),
        Err(SpeakerError::MismatchedTurn)
    ));

    // Outcome 2: transient runtime observation failure is retryable.
    let obs_err = super::speaker(
        &home,
        &active_session,
        &StubAdapter::with_error(RuntimeError::Refused("rpc timeout".into())),
    )
    .unwrap_err();
    assert!(matches!(obs_err, SpeakerError::RuntimeObservation(_)));
    assert!(obs_err.is_retryable());

    // Outcome 3: confirmed direct operator turn (no member frame) returns Ok(None).
    let mut direct = stub_thread(&active_session, SessionState::Running);
    direct.lifecycle = instrukt_runtime::ThreadLifecycle::Running {
        active_turn: Some(ActiveTurn {
            run_id: RunId::parse("run-4").unwrap(),
            input_id: Some(InputId::parse("cmd-direct").unwrap()),
            continues: None,
            started_at: now,
            opening_input: OpeningInput::from_text(Some("please check repo status")),
            typed: Vec::new(),
        }),
    };
    assert!(
        super::speaker(&home, &active_session, &StubAdapter::with_thread(direct))
            .unwrap()
            .is_none()
    );

    // A person quoting a member's exact envelope speaks as themselves: the
    // runtime's own record of who typed the input outranks what it says.
    let quoting = |typed: Vec<TypedInput>| {
        let mut thread = stub_thread(&active_session, SessionState::Running);
        thread.lifecycle = instrukt_runtime::ThreadLifecycle::Running {
            active_turn: Some(ActiveTurn {
                run_id: RunId::parse("run-5").unwrap(),
                input_id: Some(InputId::parse("typed-quote").unwrap()),
                continues: None,
                started_at: now,
                opening_input: OpeningInput::from_text(Some(&real_frame)),
                typed,
            }),
        };
        super::speaker(&home, &active_session, &StubAdapter::with_thread(thread)).unwrap()
    };
    let typed = |id: &str, text: &str| TypedInput {
        input_id: InputId::parse(id).unwrap(),
        text: OpeningText::try_from(text.to_owned()).unwrap(),
    };
    assert_eq!(quoting(vec![typed("typed-quote", &real_frame)]), None);
    // Typing into a member's turn leaves it that member's.
    assert_eq!(
        quoting(vec![typed("typed-later", "check the service")])
            .and_then(|speaker| speaker.message),
        Some("m1".to_owned())
    );
}

#[test]
fn classify_turn_holds_active_slot_when_replied_mid_turn_until_turn_exits() {
    let session: SessionRef = "t3:thread-mid-turn".parse().unwrap();
    let t0: Timestamp = "2026-11-20T10:00:00Z".parse().unwrap();
    let replied_turn = sample_turn("cmd-1", Some(t0 + SignedDuration::from_secs(5)));

    // Mid-turn: replied_at is already set, but runtime still reports active_turn.
    // Must classify as Active so handler continues holding the binding key slot.
    let mut active_thread = stub_thread(&session, SessionState::Running);
    active_thread.lifecycle = instrukt_runtime::ThreadLifecycle::Running {
        active_turn: Some(ActiveTurn {
            run_id: RunId::parse("run-1").unwrap(),
            input_id: Some(InputId::parse("cmd-1").unwrap()),
            continues: None,
            started_at: t0,
            opening_input: OpeningInput::Unavailable,
            typed: Vec::new(),
        }),
    };
    assert_eq!(
        classify_turn(
            &replied_turn,
            &active_thread,
            t0 + SignedDuration::from_secs(6),
            t0
        ),
        TurnObservation::Active {
            run_id: RunId::parse("run-1").unwrap()
        }
    );

    // Once active_turn exits and recent_turns reports Completed, classify as Completed
    // so the handler marks attempt_status='settled' and releases the key slot.
    let mut done_thread = stub_thread(&session, SessionState::InputReady);
    done_thread.recent_turns.push(ObservedTurn {
        run_id: RunId::parse("run-1").unwrap(),
        input_id: Some(InputId::parse("cmd-1").unwrap()),
        continues: None,
        state: TurnState::Completed {
            started_at: t0,
            completed_at: t0 + SignedDuration::from_secs(10),
        },
    });
    assert_eq!(
        classify_turn(
            &replied_turn,
            &done_thread,
            t0 + SignedDuration::from_secs(12),
            t0
        ),
        TurnObservation::Completed
    );
}

#[test]
fn classify_turn_handles_eviction_and_unobserved_grace_without_deadlocking() {
    let session: SessionRef = "t3:thread-evict".parse().unwrap();
    let t0: Timestamp = "2026-11-20T10:00:00Z".parse().unwrap();
    let turn = sample_turn("cmd-evict", None);

    // Full 10-entry recent_turns window strictly newer than attempt_started -> Evicted.
    let mut thread = stub_thread(&session, SessionState::InputReady);
    for i in 1..=10 {
        let ts = t0 + SignedDuration::from_secs(i * 5);
        thread.recent_turns.push(ObservedTurn {
            run_id: RunId::parse(&format!("run-newer-{i}")).unwrap(),
            input_id: Some(InputId::parse(&format!("other-{i}")).unwrap()),
            continues: None,
            state: TurnState::Completed {
                started_at: ts,
                completed_at: ts + SignedDuration::from_secs(1),
            },
        });
    }
    assert_eq!(
        classify_turn(&turn, &thread, t0 + SignedDuration::from_secs(60), t0),
        TurnObservation::Evicted
    );

    // Empty idle thread stays PreStart before UNOBSERVED_SENT_GRACE, then escalates.
    let idle = stub_thread(&session, SessionState::InputReady);
    assert_eq!(
        classify_turn(&turn, &idle, t0 + SignedDuration::from_secs(30), t0),
        TurnObservation::PreStart
    );
    assert_eq!(
        classify_turn(&turn, &idle, t0 + UNOBSERVED_SENT_GRACE, t0),
        TurnObservation::UnobservedGraceExpired
    );
}

#[test]
fn ephemeral_tracker_dedupes_refusals_and_rearms_outage_notices_on_recovery() {
    let root = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
    let home = Home::at_user_home(root.path().to_path_buf());
    let acme = ProjectSlug::parse("acme").unwrap();
    let t0: Timestamp = "2026-11-20T10:00:00Z".parse().unwrap();
    let tracker = EphemeralTracker::new();

    // Refusal dedupe: first attempt claims, repeats suppressed, different reason/sender separate.
    assert!(tracker.claim_refusal(&acme, "slack", "C1", "U1", RefusalReason::NotOwn));
    assert!(!tracker.claim_refusal(&acme, "slack", "C1", "U1", RefusalReason::NotOwn));
    assert!(tracker.claim_refusal(&acme, "slack", "C1", "U1", RefusalReason::NotAdmin));

    // Healthy admitted message shows Working and earns no notice past NOTICE_AFTER.
    tracker.register_admitted(&acme, "slack", "C1", "m1", "USTEVEN", t0);
    let shown = tracker.unfinished_for(&home, &acme, "slack");
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].status, Status::Working);
    assert!(
        tracker
            .due_notices(&acme, "slack", t0 + NOTICE_AFTER)
            .is_empty()
    );
    assert_eq!(tracker.next_notice(&acme, "slack"), None);

    // Opening outage interval transitions status to Unavailable and fires one notice after 1m.
    let t_fail = t0 + SignedDuration::from_secs(10);
    tracker.mark_unavailable(&acme, "slack", "C1", "m1", t_fail);
    assert_eq!(
        tracker.unfinished_for(&home, &acme, "slack")[0].status,
        Status::Unavailable
    );
    assert_eq!(
        tracker.next_notice(&acme, "slack"),
        Some(t_fail + NOTICE_AFTER)
    );
    let due = tracker.due_notices(&acme, "slack", t_fail + NOTICE_AFTER);
    assert_eq!(
        due,
        vec![Notice {
            conversation: "C1".into(),
            sender: "USTEVEN".into(),
            registration: None,
            reply_reference: None,
        }]
    );
    assert_eq!(
        tracker.claim_notice(&acme, "slack", &due[0], t_fail + NOTICE_AFTER),
        NoticeStep::Post
    );
    assert_eq!(
        tracker.claim_notice(&acme, "slack", &due[0], t_fail + NOTICE_AFTER),
        NoticeStep::Cancelled
    );
    assert_eq!(tracker.next_notice(&acme, "slack"), None);

    // Recovery clears outage and rearms notice for a subsequent outage.
    tracker.clear_unavailable(&acme, "slack", "C1", "m1");
    let t_fail2 = t_fail + SignedDuration::from_mins(5);
    tracker.mark_unavailable(&acme, "slack", "C1", "m1", t_fail2);
    let due2 = tracker.due_notices(&acme, "slack", t_fail2 + NOTICE_AFTER);
    assert_eq!(due2.len(), 1);
    assert_eq!(
        tracker.claim_notice(&acme, "slack", &due2[0], t_fail2 + NOTICE_AFTER),
        NoticeStep::Post
    );

    // Clearing the message (e.g. once an explicit reply posts) drops its status
    // immediately, and later active/outage updates do not re-expose status.
    let session: SessionRef = "t3:s1".parse().unwrap();
    tracker.clear_message(&acme, "slack", "C1", "m1");
    assert!(tracker.unfinished_for(&home, &acme, "slack").is_empty());
    tracker.set_active_turn(
        &acme,
        "slack",
        "C1",
        "m1",
        super::_ephemeral::ActiveTurnRef {
            binding_conversation: "C1",
            session: &session,
            input_id: Some("cmd-1"),
        },
    );
    tracker.mark_unavailable(&acme, "slack", "C1", "m1", t_fail2 + NOTICE_AFTER);
    assert!(tracker.unfinished_for(&home, &acme, "slack").is_empty());
    assert!(
        tracker
            .due_notices(&acme, "slack", t_fail2 + NOTICE_AFTER + NOTICE_AFTER)
            .is_empty()
    );
}

fn seed_dispatched<'a>(
    state: &RunnerState,
    company: &'a ProjectSlug,
    message: &'a str,
    cmd_id: &'a str,
    packet_ref: Option<&'a str>,
    is_direct: bool,
    now: Timestamp,
) -> TurnKey<'a> {
    let key = TurnKey {
        company,
        connector: "slack",
        conversation: "C1",
        message,
    };
    record_dispatched(
        state,
        &DispatchedTurn {
            key: key.clone(),
            sender: "U1",
            sender_name: "Ada",
            sender_email: None,
            sender_is_admin: false,
            is_direct,
            dispatch_command_id: Some(cmd_id),
            boundary: "0123456789abcdef0123456789abcdef",
            packet_ref,
            reply_reference: None,
            channel: None,
            gives: None,
            now,
        },
    )
    .unwrap();
    key
}

fn seed_company_home() -> (tempfile::TempDir, Home) {
    let root = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
    let company_dir = root.path().join("acme");
    instrukt_core::fsx::create_dir_all(&company_dir).unwrap();
    instrukt_core::fsx::write(
        company_dir.join("company.yaml"),
        "schema_version: 1\ncompany: acme\n",
    )
    .unwrap();
    let home = Home::at_user_home(company_dir);
    (root, home)
}

#[test]
fn prune_settled_turns_batches_old_settled_rows_sets_turns_pruned_and_keeps_unsettled() {
    let (_root, home) = seed_company_home();
    let acme = ProjectSlug::parse("acme").unwrap();
    let now: Timestamp = "2026-12-25T10:00:00Z".parse().unwrap();
    let old = now - SignedDuration::from_hours(40 * 24);
    let recent = now - SignedDuration::from_hours(2 * 24);

    let state = RunnerState::new(&home);
    let role = RoleName::parse(COMPANY_AGENT_ROLE).unwrap();
    let session: SessionRef = "t3:s1".parse().unwrap();
    let binding = ensure_binding(
        &state,
        &acme,
        "slack",
        "C1",
        None,
        &role,
        SessionScope::Conversation,
    )
    .unwrap();
    let start_req = serde_json::to_string(&dummy_runtime_start(
        &binding.semantic_key,
        "s1",
        "cmd-open",
    ))
    .unwrap();
    set_binding_request(&state, &binding, "C1", "m-recent", &start_req).unwrap();
    set_binding_session(&state, &binding, &session).unwrap();

    // Exact ±1s cutoff edge cases: cutoff - 1s is pruned; cutoff + 1s and unsettled retry_pending survive.
    let cutoff = now - SignedDuration::from_hours(30 * 24);
    let second = SignedDuration::from_secs(1);
    for (msg, settled_at, retry_pending) in [
        ("m-cutoff-old", Some(cutoff - second), false),
        ("m-cutoff-young", Some(cutoff + second), false),
        ("m-retry-pending", None, true),
    ] {
        let key = seed_dispatched(
            &state,
            &acme,
            msg,
            msg,
            None,
            true,
            settled_at.unwrap_or(now),
        );
        if let Some(ts) = settled_at {
            mark_settled(&state, &key, None, ts).unwrap();
        } else if retry_pending {
            mark_retry_pending(&state, &key, "transient", now).unwrap();
        }
    }

    // Insert 120 old settled turns, 1 recent settled turn, and 1 unsettled old turn.
    for i in 0..120 {
        let msg = format!("m-old-{i:03}");
        let cmd = format!("cmd-old-{i:03}");
        let ts = old + SignedDuration::from_secs(i);
        let key = seed_dispatched(&state, &acme, &msg, &cmd, None, false, ts);
        mark_settled(&state, &key, None, ts).unwrap();
    }
    let recent_key = seed_dispatched(&state, &acme, "m-recent", "cmd-recent", None, false, recent);
    mark_settled(&state, &recent_key, None, recent).unwrap();
    seed_dispatched(
        &state,
        &acme,
        "m-unsettled",
        "cmd-unsettled",
        None,
        false,
        old,
    );

    // First pass deletes a bounded batch of 100 and marks turns_pruned = 1 (observed via membership).
    let first_deleted = prune_settled_turns(&home, now).unwrap();
    assert_eq!(first_deleted, 100);
    assert_eq!(
        membership(&home).unwrap().input(
            &session,
            Some(&InputId::parse("cmd-unknown").unwrap()),
            None
        ),
        Membership::Unavailable
    );

    // Second pass deletes the remaining 21 old settled rows (20 old + 1 cutoff-1s) and preserves cutoff+1s, recent, retry_pending, and unsettled.
    let second_deleted = prune_settled_turns(&home, now).unwrap();
    assert_eq!(second_deleted, 21);
    let exists = |msg: &str| {
        turn_exists(
            &state,
            &TurnKey {
                company: &acme,
                connector: "slack",
                conversation: "C1",
                message: msg,
            },
        )
        .unwrap()
    };
    assert!(!exists("m-cutoff-old"));
    for i in 0..120 {
        assert!(!exists(&format!("m-old-{i:03}")));
    }
    for msg in [
        "m-cutoff-young",
        "m-recent",
        "m-retry-pending",
        "m-unsettled",
    ] {
        assert!(exists(msg), "{msg} must survive pruning");
    }

    // Per-registration row cap (MAX_SETTLED_TURNS_PER_BINDING) prunes only the overflowing push registration.
    let (_cap_root, cap_home) = seed_company_home();
    let cap_state = RunnerState::new(&cap_home);
    let sess_a: SessionRef = "t3:cap-a".parse().unwrap();
    let sess_b: SessionRef = "t3:cap-b".parse().unwrap();
    let reg_a = "teams:tenant-a/app-a";
    let reg_b = "teams:tenant-a/app-b";
    let conv_a = super::_binding::storage_conversation("19:chat@thread.v2", Some(reg_a)).unwrap();
    let conv_b = super::_binding::storage_conversation("19:chat@thread.v2", Some(reg_b)).unwrap();
    let bind_a = ensure_binding(
        &cap_state,
        &acme,
        "teams",
        &conv_a,
        Some(reg_a),
        &role,
        SessionScope::Company,
    )
    .unwrap();
    let bind_b = ensure_binding(
        &cap_state,
        &acme,
        "teams",
        &conv_b,
        Some(reg_b),
        &role,
        SessionScope::Company,
    )
    .unwrap();
    set_binding_request(
        &cap_state,
        &bind_a,
        &conv_a,
        "m-a-0",
        &serde_json::to_string(&dummy_runtime_start(
            &bind_a.semantic_key,
            "cap-a",
            "cmd-a-open",
        ))
        .unwrap(),
    )
    .unwrap();
    set_binding_session(&cap_state, &bind_a, &sess_a).unwrap();
    set_binding_request(
        &cap_state,
        &bind_b,
        &conv_b,
        "m-b-0",
        &serde_json::to_string(&dummy_runtime_start(
            &bind_b.semantic_key,
            "cap-b",
            "cmd-b-open",
        ))
        .unwrap(),
    )
    .unwrap();
    set_binding_session(&cap_state, &bind_b, &sess_b).unwrap();
    let seed_teams = |conv: &str, msg: &str, cmd: &str, ts: Timestamp| {
        let key = TurnKey {
            company: &acme,
            connector: "teams",
            conversation: conv,
            message: msg,
        };
        record_dispatched(
            &cap_state,
            &DispatchedTurn {
                key: key.clone(),
                sender: "U1",
                sender_name: "Ada",
                sender_email: None,
                sender_is_admin: false,
                is_direct: false,
                dispatch_command_id: Some(cmd),
                boundary: "0123456789abcdef0123456789abcdef",
                packet_ref: None,
                reply_reference: None,
                channel: None,
                gives: None,
                now: ts,
            },
        )
        .unwrap();
        mark_settled(&cap_state, &key, None, ts).unwrap();
    };
    for i in 0..(MAX_SETTLED_TURNS_PER_BINDING + 2) {
        seed_teams(
            &conv_a,
            &format!("m-a-{i}"),
            &format!("cmd-a-{i}"),
            recent + SignedDuration::from_secs(i),
        );
    }
    seed_teams(&conv_b, "m-b-0", "cmd-b-0", recent);
    assert_eq!(prune_settled_turns(&cap_home, now).unwrap(), 2);
    assert!(
        turn_exists(
            &cap_state,
            &TurnKey {
                company: &acme,
                connector: "teams",
                conversation: &conv_b,
                message: "m-b-0"
            }
        )
        .unwrap()
    );
    let cap_mem = membership(&cap_home).unwrap();
    assert_eq!(
        cap_mem.input(&sess_a, Some(&InputId::parse("cmd-unknown").unwrap()), None),
        Membership::Unavailable
    );
    assert_eq!(
        cap_mem.input(&sess_b, Some(&InputId::parse("cmd-unknown").unwrap()), None),
        Membership::NotMember
    );
}

#[test]
fn cold_membership_preserves_safety_across_retry_count_and_turns_pruned() {
    let (_root, home) = seed_company_home();
    let acme = ProjectSlug::parse("acme").unwrap();
    let session: SessionRef = "t3:s-cold".parse().unwrap();
    let now: Timestamp = "2026-11-20T10:00:00Z".parse().unwrap();

    let state = RunnerState::new(&home);
    let role = RoleName::parse(COMPANY_AGENT_ROLE).unwrap();
    let binding = ensure_binding(
        &state,
        &acme,
        "slack",
        "C1",
        None,
        &role,
        SessionScope::Conversation,
    )
    .unwrap();
    let start_req = serde_json::to_string(&dummy_runtime_start(
        &binding.semantic_key,
        "s-cold",
        "cmd-open",
    ))
    .unwrap();
    set_binding_request(&state, &binding, "C1", "m1", start_req.as_str()).unwrap();
    set_binding_session(&state, &binding, &session).unwrap();

    let key = seed_dispatched(&state, &acme, "m1", "cmd-1", Some("pkt-1"), false, now);

    // Complete binding with retry_count == 0 and turns_pruned == 0: known is Confirmed, unknown is NotMember.
    let snap = membership(&home).unwrap();
    assert_eq!(
        snap.input(&session, Some(&InputId::parse("cmd-1").unwrap()), None),
        Membership::Confirmed
    );
    assert_eq!(
        snap.input(
            &session,
            Some(&InputId::parse("cmd-unknown").unwrap()),
            None
        ),
        Membership::NotMember
    );

    // After a retry (retry_count > 0), unknown input becomes Unavailable while known stays Confirmed.
    mark_retry_pending(&state, &key, "failed", now).unwrap();
    let snap_retry = membership(&home).unwrap();
    assert_eq!(
        snap_retry.input(&session, Some(&InputId::parse("cmd-1").unwrap()), None),
        Membership::Confirmed
    );
    assert_eq!(
        snap_retry.input(
            &session,
            Some(&InputId::parse("cmd-unknown").unwrap()),
            None
        ),
        Membership::Unavailable
    );

    // Separate binding with retry_count == 0 on active turns and turns_pruned == 1: unknown input stays Unavailable.
    let pruned_session: SessionRef = "t3:s-cold-pruned".parse().unwrap();
    let binding2 = ensure_binding(
        &state,
        &acme,
        "slack",
        "C2",
        None,
        &role,
        SessionScope::Conversation,
    )
    .unwrap();
    let start_req2 = serde_json::to_string(&dummy_runtime_start(
        &binding2.semantic_key,
        "s-cold-pruned",
        "cmd-open-2",
    ))
    .unwrap();
    set_binding_request(&state, &binding2, "C2", "m2-live", &start_req2).unwrap();
    set_binding_session(&state, &binding2, &pruned_session).unwrap();
    let old_ts = now - SignedDuration::from_hours(40 * 24);
    let old_k = TurnKey {
        company: &acme,
        connector: "slack",
        conversation: "C2",
        message: "m2-old",
    };
    record_dispatched(
        &state,
        &DispatchedTurn {
            key: old_k.clone(),
            sender: "U1",
            sender_name: "Ada",
            sender_email: None,
            sender_is_admin: false,
            is_direct: false,
            dispatch_command_id: Some("cmd-2-old"),
            boundary: "0123456789abcdef0123456789abcdef",
            packet_ref: None,
            reply_reference: None,
            channel: None,
            gives: None,
            now: old_ts,
        },
    )
    .unwrap();
    mark_settled(&state, &old_k, None, old_ts).unwrap();
    let live_k = TurnKey {
        company: &acme,
        connector: "slack",
        conversation: "C2",
        message: "m2-live",
    };
    record_dispatched(
        &state,
        &DispatchedTurn {
            key: live_k.clone(),
            sender: "U1",
            sender_name: "Ada",
            sender_email: None,
            sender_is_admin: false,
            is_direct: false,
            dispatch_command_id: Some("cmd-2-live"),
            boundary: "0123456789abcdef0123456789abcdef",
            packet_ref: Some("pkt-2"),
            reply_reference: None,
            channel: None,
            gives: None,
            now,
        },
    )
    .unwrap();
    mark_replied(&state, &live_k, Some("post-2"), now, now).unwrap();
    assert_eq!(prune_settled_turns(&home, now).unwrap(), 1);
    let snap_pruned = membership(&home).unwrap();
    assert_eq!(
        snap_pruned.input(
            &pruned_session,
            Some(&InputId::parse("cmd-2-live").unwrap()),
            None
        ),
        Membership::Confirmed
    );
    assert_eq!(
        snap_pruned.input(
            &pruned_session,
            Some(&InputId::parse("cmd-unknown").unwrap()),
            None
        ),
        Membership::Unavailable
    );
}

#[test]
fn a_message_may_have_a_pruned_turn_only_when_no_kept_turn_settled_before_it() {
    let (_root, home) = seed_company_home();
    let acme = ProjectSlug::parse("acme").unwrap();
    let state = RunnerState::new(&home);
    let role = RoleName::parse(COMPANY_AGENT_ROLE).unwrap();
    ensure_binding(
        &state,
        &acme,
        "slack",
        "C1",
        None,
        &role,
        SessionScope::Conversation,
    )
    .unwrap();
    let now: Timestamp = "2026-11-20T10:00:00Z".parse().unwrap();
    let kept_at = now - SignedDuration::from_hours(24);
    let pruned_at = now - SignedDuration::from_hours(40 * 24);
    for (message, at) in [("m-old", pruned_at), ("m-kept", kept_at)] {
        let key = seed_dispatched(&state, &acme, message, message, None, false, at);
        mark_settled(&state, &key, None, at).unwrap();
    }
    let edited = TurnKey {
        company: &acme,
        connector: "slack",
        conversation: "C1",
        message: "m-edited",
    };
    assert!(!turn_may_be_pruned(&state, &edited, None, pruned_at).unwrap());

    assert_eq!(prune_settled_turns(&home, now).unwrap(), 1);

    assert!(turn_may_be_pruned(&state, &edited, None, pruned_at).unwrap());
    assert!(!turn_may_be_pruned(&state, &edited, None, now).unwrap());
}

#[test]
fn a_declined_edit_leaves_its_conversation_unbound_when_the_scope_changes() {
    let (_root, home) = seed_company_home();
    let acme = ProjectSlug::parse("acme").unwrap();
    let state = RunnerState::new(&home);
    let role = RoleName::parse(COMPANY_AGENT_ROLE).unwrap();
    let bind = |scope| ensure_binding(&state, &acme, "slack", "C1", None, &role, scope).unwrap();
    let shared = bind(SessionScope::Company);
    let now: Timestamp = "2026-11-20T10:00:00Z".parse().unwrap();
    let key = TurnKey {
        company: &acme,
        connector: "slack",
        conversation: "C1",
        message: "m1",
    };
    claim_edit(&state, &key, "U1", false, now, now).unwrap();
    settle_declined_edit(&state, &key, now).unwrap();

    let own = bind(SessionScope::Conversation);

    assert_ne!(own.semantic_key, shared.semantic_key);
}

#[test]
fn a_conversation_keeps_its_session_when_its_connector_turns_company_wide() {
    let (_root, home) = seed_company_home();
    let acme = ProjectSlug::parse("acme").unwrap();
    let state = RunnerState::new(&home);
    let role = RoleName::parse(COMPANY_AGENT_ROLE).unwrap();
    let bind = |conversation, scope| {
        ensure_binding(&state, &acme, "slack", conversation, None, &role, scope).unwrap()
    };
    let old = bind("C1", SessionScope::Conversation);

    let kept = bind("C1", SessionScope::Company);
    let new = bind("D9", SessionScope::Company);

    assert_eq!(kept.semantic_key, old.semantic_key);
    assert_ne!(new.semantic_key, old.semantic_key);
    // Messages queue behind the session that will take them.
    let queue = |conversation| {
        binding_key_for(
            &state,
            &acme,
            "slack",
            conversation,
            None,
            SessionScope::Company,
        )
        .unwrap()
    };
    assert_eq!(queue("C1"), old.semantic_key);
    assert_eq!(queue("D9"), new.semantic_key);
}

#[test]
fn waiting_session_settles_turns_and_active_speaker_still_fails_closed() {
    let session: SessionRef = "t3:thread-wait".parse().unwrap();
    let t0: Timestamp = "2026-11-20T10:00:00Z".parse().unwrap();
    let replied_turn = sample_turn("cmd-wait-1", Some(t0 + SignedDuration::from_secs(5)));
    let waiting_thread = stub_thread(&session, SessionState::Waiting);
    assert_eq!(
        classify_turn(
            &replied_turn,
            &waiting_thread,
            t0 + SignedDuration::from_secs(6),
            t0
        ),
        TurnObservation::Completed
    );
    let unreplied = sample_turn("cmd-wait-2", None);
    assert_eq!(
        classify_turn(
            &unreplied,
            &waiting_thread,
            t0 + SignedDuration::from_secs(30),
            t0
        ),
        TurnObservation::PreStart
    );
    assert_eq!(
        classify_turn(&unreplied, &waiting_thread, t0 + UNOBSERVED_SENT_GRACE, t0),
        TurnObservation::UnobservedGraceExpired
    );
    let root = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
    let home = Home::at_user_home(root.path().to_path_buf());
    let state = RunnerState::new(&home);
    let binding = ensure_binding(
        &state,
        &ProjectSlug::parse("acme").unwrap(),
        "slack",
        "D_WAIT",
        None,
        &RoleName::parse("company-agent").unwrap(),
        SessionScope::Conversation,
    )
    .unwrap();
    set_binding_session(&state, &binding, &session).unwrap();
    let err =
        super::speaker(&home, &session, &StubAdapter::with_thread(waiting_thread)).unwrap_err();
    assert!(matches!(
        err,
        SpeakerError::NotRunning {
            presence: Presence::Present,
            state: SessionState::Waiting
        }
    ));
}

#[test]
fn stored_states_read_back_as_their_variants() {
    for state in [
        ConnectionState::Connecting,
        ConnectionState::Connected,
        ConnectionState::Failed,
        ConnectionState::Stopped,
    ] {
        assert_eq!(ConnectionState::parse(state.as_str()), Some(state));
    }
    for status in [
        AttemptStatus::Dispatched,
        AttemptStatus::RetryPending,
        AttemptStatus::Settled,
    ] {
        assert_eq!(AttemptStatus::parse(status.as_str()), Some(status));
    }
}

#[path = "_turn_file_tests.rs"]
mod turn_file_flow;

#[test]
fn a_channels_changes_count_as_given_once_their_message_is_answered_and_not_when_it_fails() {
    use super::_channel_store::{given, note_channel_change, notes};
    use super::_store::{ensure_channel_binding, mark_replied, mark_retry_pending};
    use instrukt_connector::ChannelNote;

    let root = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
    let home = Home::at_user_home(root.path().to_path_buf());
    let state = RunnerState::new(&home);
    let acme = ProjectSlug::parse("acme").unwrap();
    let role = RoleName::parse(COMPANY_AGENT_ROLE).unwrap();
    let session: SessionRef = "t3:thread-1".parse().unwrap();
    let binding = ensure_channel_binding(&state, &acme, "slack", "C1", &role).unwrap();
    set_binding_session(&state, &binding, &session).unwrap();
    let now: Timestamp = "2026-11-20T10:00:00Z".parse().unwrap();
    let noted = |thread: &str, at: Timestamp| {
        let note = ChannelNote {
            channel: "C1".into(),
            thread: thread.into(),
            removed: None,
        };
        note_channel_change(&state, &acme, "slack", &note, at).unwrap();
    };
    noted("before-the-reading", now - SignedDuration::from_secs(1));
    noted("after-the-reading", now + SignedDuration::from_secs(1));
    let k = TurnKey {
        company: &acme,
        connector: "slack",
        conversation: "C1/1.0",
        message: "1.0",
    };
    let read_us = now.as_microsecond();
    let gives = format!(
        r#"{{"read_us":{read_us},"called_us":1,"top":{{"through_us":1,"replies":0,"posts":{{}}}},"threads":{{}}}}"#
    );
    record_dispatched(
        &state,
        &DispatchedTurn {
            key: k.clone(),
            sender: "U1",
            sender_name: "Anna",
            sender_email: None,
            sender_is_admin: false,
            is_direct: false,
            dispatch_command_id: Some("cmd-1"),
            boundary: "0123456789abcdef",
            packet_ref: None,
            reply_reference: None,
            channel: Some("C1"),
            gives: Some(&gives),
            now,
        },
    )
    .unwrap();
    let held = |receiver: &SessionRef| {
        given(&state, &acme, "slack", "C1", Some(receiver))
            .unwrap()
            .map(|given| given.read_us())
    };
    mark_retry_pending(&state, &k, "the turn failed", now).unwrap();
    assert_eq!(held(&session), None);
    assert_eq!(notes(&state, &acme, "slack", "C1").unwrap().len(), 2);

    mark_replied(&state, &k, None, now, now).unwrap();
    assert_eq!(held(&session), Some(read_us));
    let waiting = notes(&state, &acme, "slack", "C1").unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].thread, "after-the-reading");
    // A session that takes its place was never called there.
    assert_eq!(held(&"t3:thread-2".parse().unwrap()), None);
}

#[test]
fn a_channel_taken_back_keeps_what_was_given_until_its_last_message_has_settled() {
    use super::_channel_store::{given_in_channel, note_channel_change, notes, prune_channels};
    use super::_store::{ensure_channel_binding, mark_replied, mark_retry_pending, mark_settled};
    use instrukt_connector::ChannelNote;

    let root = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
    let home = Home::at_user_home(root.path().to_path_buf());
    let state = RunnerState::new(&home);
    let acme = ProjectSlug::parse("acme").unwrap();
    let role = RoleName::parse(COMPANY_AGENT_ROLE).unwrap();
    let binding = ensure_channel_binding(&state, &acme, "slack", "C1", &role).unwrap();
    set_binding_session(&state, &binding, &"t3:thread-1".parse().unwrap()).unwrap();
    let now: Timestamp = "2026-11-20T10:00:00Z".parse().unwrap();
    let read_us = now.as_microsecond();
    let gives = format!(
        r#"{{"read_us":{read_us},"called_us":1,"top":{{"through_us":1,"replies":0,"posts":{{}}}},"threads":{{}}}}"#
    );
    let dispatched = |message: &'static str, conversation: &'static str| {
        let key = TurnKey {
            company: &acme,
            connector: "slack",
            conversation,
            message,
        };
        record_dispatched(
            &state,
            &DispatchedTurn {
                key: key.clone(),
                sender: "U1",
                sender_name: "Anna",
                sender_email: None,
                sender_is_admin: false,
                is_direct: false,
                dispatch_command_id: Some(message),
                boundary: "0123456789abcdef",
                packet_ref: None,
                reply_reference: None,
                channel: Some("C1"),
                gives: Some(&gives),
                now,
            },
        )
        .unwrap();
        key
    };
    let kept = || {
        let given = given_in_channel(&state, &acme, "slack", "C1").unwrap();
        let noted = notes(&state, &acme, "slack", "C1").unwrap();
        (given.is_some(), noted.len())
    };
    // One message failed and waits for its next attempt; a later one was
    // answered.
    let failed = dispatched("1.0", "C1/1.0");
    mark_retry_pending(&state, &failed, "the turn failed", now).unwrap();
    let answered = dispatched("2.0", "C1/2.0");
    mark_replied(&state, &answered, None, now, now).unwrap();
    mark_settled(&state, &answered, None, now).unwrap();
    let note = ChannelNote {
        channel: "C1".into(),
        thread: "3.0".into(),
        removed: None,
    };
    note_channel_change(&state, &acme, "slack", &note, now).unwrap();

    prune_channels(&state, "[]").unwrap();
    assert_eq!(kept(), (true, 1));

    mark_settled(&state, &failed, None, now).unwrap();
    prune_channels(&state, "[]").unwrap();
    assert_eq!(kept(), (false, 0));
}
