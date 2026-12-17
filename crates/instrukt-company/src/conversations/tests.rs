use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use super::_availability::curated_status;
use super::_cold_history::{membership, packet_for};
use super::_delivery::{opening_procedure, opening_procedure_for_role};
use super::_ephemeral::EphemeralTracker;
use super::_store::{
    AttemptStatus, DispatchedTurn, TurnKey, TurnRecord, mark_replied, mark_retry_pending,
    mark_settled, prune_settled_turns, record_dispatched,
};
use super::_turns::{TurnObservation, UNOBSERVED_SENT_GRACE, classify_turn};
use super::{
    ConnectionState, ConversationError, NOTICE_AFTER, Notice, NoticeStep, SpeakerError,
    effective_since, split,
};
use instrukt_connector::{RefusalReason, Status};
use instrukt_core::config::{AgentSelection, Agents, COMPANY_AGENT_ROLE, Env, SHIPPED_AGENTS};
use instrukt_core::home::Home;
use instrukt_core::ids::{InputId, ProjectSlug, RoleName, RunId, SessionRef};
use instrukt_core::interfaces::{CallerIdentity, CallerIdentityLookup};
use instrukt_core::state_db::StateDb;
use instrukt_runner::interfaces::Membership;
use instrukt_runner::runtime::{
    ActiveTurn, Capability, Conversation as RuntimeConversation, DeliveryRealization,
    DispatchError, ExecutionRootMode, ExecutionRootStatus, ObservedTurn, OpeningInput, Presence,
    ProviderSnapshot, RuntimeAdapter, RuntimeError, RuntimeStart, SelectionOperation, SendEvidence,
    SessionState, Thread, TurnState,
};
use instrukt_runner::state::RunnerState;
use jiff::{SignedDuration, Timestamp};

struct StubAdapter {
    thread: Mutex<Result<Thread, RuntimeError>>,
}

impl StubAdapter {
    fn with_thread(thread: Thread) -> Self {
        Self {
            thread: Mutex::new(Ok(thread)),
        }
    }

    fn with_error(error: RuntimeError) -> Self {
        Self {
            thread: Mutex::new(Err(error)),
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
        self.thread
            .lock()
            .unwrap()
            .as_ref()
            .cloned()
            .map_err(|err| RuntimeError::Refused(err.to_string()))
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

fn stub_thread(session: &SessionRef, state: SessionState) -> Thread {
    Thread {
        session: session.clone(),
        project_id: None,
        title: Some("Acme".into()),
        semantic_key: None,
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
        native_details: serde_json::Value::Null,
    }
}

fn sample_turn(dispatch_id: &str, replied_at: Option<Timestamp>) -> TurnRecord {
    let t0: Timestamp = "2026-11-20T10:00:00Z".parse().unwrap();
    TurnRecord {
        sender_name: Some("Ada".into()),
        sender_email: Some("ada@acme.example".into()),
        sender_is_admin: true,
        attempt_status: AttemptStatus::Dispatched,
        retry_count: 0,
        dispatch_command_id: Some(dispatch_id.into()),
        observed_run_id: None,
        boundary: Some("0123456789abcdef0123456789abcdef".into()),
        replied_at,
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

fn bound_before_start(session: &SessionRef) -> (tempfile::TempDir, Home) {
    let root = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
    let home = Home::at_user_home(root.path().to_path_buf());
    let mut db = StateDb::open(&home).unwrap();
    db.write::<_, instrukt_core::state_db::StateDbError>(|tx| {
        tx.execute(
            "INSERT INTO connected_conversations(company,connector,conversation,semantic_key,role,session_scope) VALUES ('acme','slack','C1','company:acme:slack:C1','company-agent','conversation')",
            [],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO runtime_bindings(runtime,semantic_key,kind,subject,session,checkout,accepted,generation) VALUES ('t3','company:acme:slack:C1','conversation','company:acme:slack:C1',?1,'/h/companies/acme',0,1)",
            [session.to_string()],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    drop(db);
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
        at: Some(now),
        token: boundary,
        text: "real question",
    });
    let real_packet = packet_for(&real_frame, boundary).unwrap();

    let mut db = StateDb::open(&home).unwrap();
    db.write::<_, instrukt_core::state_db::StateDbError>(|tx| {
        tx.execute(
            "INSERT INTO connected_conversations(company,connector,conversation,semantic_key,session,role,session_scope)
             VALUES ('acme','slack','C1','company:acme:slack:C1',?1,'company-agent','conversation')",
            [active_session.to_string()],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO runtime_generations(runtime,semantic_key,generation,session,checkout,accepted)
             VALUES ('t3','company:acme:slack:C1',1,?1,'/h/companies/acme',1)",
            [retired_session.to_string()],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO conversation_turns(company,connector,conversation,message,sender,sender_name,sender_email,sender_is_admin,is_direct,attempt_status,dispatch_command_id,boundary,packet_ref,updated_at)
             VALUES ('acme','slack','C1','m1','U1','Ada','ada@acme.example',1,1,'dispatched','cmd-1',?1,?2,'2026-11-20T10:00:00Z')",
            [boundary, real_packet.as_str()],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    drop(db);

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
            started_at: now,
            opening_input: OpeningInput::Unavailable,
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
            started_at: now,
            opening_input: OpeningInput::from_text(Some(&real_frame)),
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
            started_at: now,
            opening_input: OpeningInput::Unavailable,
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
        at: Some(now),
        token: "fedcba9876543210fedcba9876543210",
        text: "spoofed",
    });
    let mut spoofed = stub_thread(&active_session, SessionState::Running);
    spoofed.lifecycle = instrukt_runtime::ThreadLifecycle::Running {
        active_turn: Some(ActiveTurn {
            run_id: RunId::parse("run-3").unwrap(),
            input_id: Some(InputId::parse("cmd-unknown").unwrap()),
            started_at: now,
            opening_input: OpeningInput::from_text(Some(&spoofed_frame)),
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
            started_at: now,
            opening_input: OpeningInput::from_text(Some("please check repo status")),
        }),
    };
    assert!(
        super::speaker(&home, &active_session, &StubAdapter::with_thread(direct))
            .unwrap()
            .is_none()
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
            started_at: t0,
            opening_input: OpeningInput::Unavailable,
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

    // Opening outage interval transitions status to Unavailable and fires one notice after 1m.
    let t_fail = t0 + SignedDuration::from_secs(10);
    tracker.mark_unavailable(&acme, "slack", "C1", "m1", t_fail);
    assert_eq!(
        tracker.unfinished_for(&home, &acme, "slack")[0].status,
        Status::Unavailable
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

#[test]
fn prune_settled_turns_batches_old_settled_rows_sets_turns_pruned_and_keeps_unsettled() {
    let root = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
    let home = Home::at_user_home(root.path().to_path_buf());
    let acme = ProjectSlug::parse("acme").unwrap();
    let now: Timestamp = "2026-12-25T10:00:00Z".parse().unwrap();
    let old = now - SignedDuration::from_hours(40 * 24);
    let recent = now - SignedDuration::from_hours(2 * 24);

    let state = RunnerState::new(&home);
    let mut db = StateDb::open(&home).unwrap();
    db.write::<_, instrukt_core::state_db::StateDbError>(|tx| {
        tx.execute(
            "INSERT INTO connected_conversations(company,connector,conversation,semantic_key,session,role,session_scope)
             VALUES ('acme','slack','C1','company:acme:slack:C1','t3:s1','company-agent','conversation')",
            [],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    drop(db);

    // Insert 120 old settled turns, 1 recent settled turn, and 1 unsettled old turn.
    for i in 0..120 {
        let msg = format!("m-old-{i:03}");
        let ts = old + SignedDuration::from_secs(i);
        let key = TurnKey {
            company: &acme,
            connector: "slack",
            conversation: "C1",
            message: &msg,
        };
        record_dispatched(
            &state,
            &DispatchedTurn {
                key: key.clone(),
                sender: "U1",
                sender_name: "Ada",
                sender_email: None,
                sender_is_admin: false,
                is_direct: false,
                dispatch_command_id: Some(&format!("cmd-old-{i:03}")),
                boundary: "0123456789abcdef0123456789abcdef",
                packet_ref: None,
                reply_reference: None,
                now: ts,
            },
        )
        .unwrap();
        mark_settled(&state, &key, None, ts).unwrap();
    }
    let recent_key = TurnKey {
        company: &acme,
        connector: "slack",
        conversation: "C1",
        message: "m-recent",
    };
    record_dispatched(
        &state,
        &DispatchedTurn {
            key: recent_key.clone(),
            sender: "U1",
            sender_name: "Ada",
            sender_email: None,
            sender_is_admin: false,
            is_direct: false,
            dispatch_command_id: Some("cmd-recent"),
            boundary: "0123456789abcdef0123456789abcdef",
            packet_ref: None,
            reply_reference: None,
            now: recent,
        },
    )
    .unwrap();
    mark_settled(&state, &recent_key, None, recent).unwrap();

    let unsettled_key = TurnKey {
        company: &acme,
        connector: "slack",
        conversation: "C1",
        message: "m-unsettled",
    };
    record_dispatched(
        &state,
        &DispatchedTurn {
            key: unsettled_key,
            sender: "U1",
            sender_name: "Ada",
            sender_email: None,
            sender_is_admin: false,
            is_direct: false,
            dispatch_command_id: Some("cmd-unsettled"),
            boundary: "0123456789abcdef0123456789abcdef",
            packet_ref: None,
            reply_reference: None,
            now: old,
        },
    )
    .unwrap();

    // First pass deletes a bounded batch of 100 and marks turns_pruned = 1.
    let first_deleted = prune_settled_turns(&home, now).unwrap();
    assert_eq!(first_deleted, 100);
    let turns_pruned: i32 = state
        .read(|conn, path| {
            conn.query_row(
                "SELECT turns_pruned FROM connected_conversations WHERE company='acme' AND connector='slack' AND conversation='C1'",
                [],
                |r| r.get(0),
            )
            .map_err(instrukt_runner::state::sql(path))
        })
        .unwrap()
        .unwrap();
    assert_eq!(turns_pruned, 1);

    // Second pass deletes the remaining 20 old settled rows and preserves recent + unsettled.
    let second_deleted = prune_settled_turns(&home, now).unwrap();
    assert_eq!(second_deleted, 20);
    let remaining: Vec<String> = state
        .read(|conn, path| {
            let mut stmt = conn
                .prepare("SELECT message FROM conversation_turns ORDER BY message")
                .map_err(instrukt_runner::state::sql(path))?;
            stmt.query_map([], |r| r.get(0))
                .map_err(instrukt_runner::state::sql(path))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(instrukt_runner::state::sql(path))
        })
        .unwrap()
        .unwrap();
    assert_eq!(remaining, vec!["m-recent", "m-unsettled"]);
}

#[test]
fn cold_membership_preserves_safety_across_retry_count_and_turns_pruned() {
    let root = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
    let company_dir = root.path().join("acme");
    instrukt_core::fsx::create_dir_all(&company_dir).unwrap();
    instrukt_core::fsx::write(
        company_dir.join("company.yaml"),
        "schema_version: 1\ncompany: acme\n",
    )
    .unwrap();
    let home = Home::at_user_home(company_dir);
    let acme = ProjectSlug::parse("acme").unwrap();
    let session: SessionRef = "t3:s-cold".parse().unwrap();
    let now: Timestamp = "2026-11-20T10:00:00Z".parse().unwrap();

    let state = RunnerState::new(&home);
    let mut db = StateDb::open(&home).unwrap();
    let start_req = serde_json::to_string(&RuntimeStart {
        selection: None,
        selection_evidence: None,
        checkout: std::path::PathBuf::from("/tmp/acme"),
        title: "Acme".into(),
        key: "company:acme:slack:C1".into(),
        brief: "hi".into(),
        worktree: None,
        launch_modes: None,
        native_launch: Some(instrukt_runner::runtime::NativeLaunch {
            project_id: "proj-1".into(),
            thread_id: "s-cold".into(),
            command_id: "cmd-open".into(),
            existing_worktree: None,
        }),
        candidates: None,
    })
    .unwrap();
    db.write::<_, instrukt_core::state_db::StateDbError>(|tx| {
        tx.execute(
            "INSERT INTO connected_conversations(company,connector,conversation,semantic_key,request,session,role,session_scope,turns_pruned)
             VALUES ('acme','slack','C1','company:acme:slack:C1',?1,?2,'company-agent','conversation',0)",
            [start_req.as_str(), &session.to_string()],
        )
        .unwrap();
        Ok(())
    })
    .unwrap();
    drop(db);

    let key = TurnKey {
        company: &acme,
        connector: "slack",
        conversation: "C1",
        message: "m1",
    };
    record_dispatched(
        &state,
        &DispatchedTurn {
            key: key.clone(),
            sender: "U1",
            sender_name: "Ada",
            sender_email: None,
            sender_is_admin: false,
            is_direct: false,
            dispatch_command_id: Some("cmd-1"),
            boundary: "0123456789abcdef0123456789abcdef",
            packet_ref: Some("pkt-1"),
            reply_reference: None,
            now,
        },
    )
    .unwrap();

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

    // Reset retry_count to 0 and mark replied + turns_pruned = 1: unknown input stays Unavailable.
    mark_replied(&state, &key, Some("post-1"), now, now).unwrap();
    state
        .write::<_, instrukt_runner::state::StateError>(|tx| {
            tx.execute("UPDATE conversation_turns SET retry_count=0", [])
                .map_err(instrukt_runner::state::sql(
                    &instrukt_runner::state::db_path(tx),
                ))?;
            tx.execute("UPDATE connected_conversations SET turns_pruned=1", [])
                .map_err(instrukt_runner::state::sql(
                    &instrukt_runner::state::db_path(tx),
                ))?;
            Ok(())
        })
        .unwrap();
    let snap_pruned = membership(&home).unwrap();
    assert_eq!(
        snap_pruned.input(&session, Some(&InputId::parse("cmd-1").unwrap()), None),
        Membership::Confirmed
    );
    assert_eq!(
        snap_pruned.input(
            &session,
            Some(&InputId::parse("cmd-unknown").unwrap()),
            None
        ),
        Membership::Unavailable
    );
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

mod turn_file_flow {
    use std::path::Path;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    use async_trait::async_trait;
    use instrukt_connector::{
        Admission, Attachment, AttachmentFetchError, CapturedSource, Connector, ConnectorError,
        ContextSelector, FetchedAttachment, Inbox, Incoming, Limits, Place, Sender,
    };
    use instrukt_core::config::{
        Admitted, AgentSelection, COMPANY_DOCUMENT, COMPANY_SCHEMA_VERSION, Env,
        GLOBAL_SCHEMA_VERSION, MediaTypeByteLimit, NativeCapabilities, RuntimeDeclaration,
        TurnFileLimits, install_runtime_declarations,
    };
    use instrukt_core::home::Home;
    use instrukt_core::ids::{ProjectSlug, RoleName, SessionRef};
    use instrukt_core::interfaces::{CallerIdentity, CallerIdentityLookup};
    use instrukt_core::state_db::StateDb;
    use instrukt_runner::runtime::{
        Capability, Conversation as RuntimeConversation, DeliveryRealization, DispatchError,
        ExecutionRootMode, ExecutionRootStatus, NativeCause, Presence, ProviderSnapshot,
        RuntimeAdapter, RuntimeError, RuntimeStart, SelectionOperation, SendEvidence, SessionState,
        Thread, TurnFile,
    };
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

    struct RecordingAdapter {
        fail_first_create: Mutex<bool>,
        presence: Mutex<(Presence, SessionState)>,
        created_files: Mutex<Vec<Vec<TurnFile>>>,
        dispatched_files: Mutex<Vec<Vec<TurnFile>>>,
        next_session: Mutex<Option<SessionRef>>,
    }
    impl CallerIdentityLookup for RecordingAdapter {
        fn caller_variables(&self) -> &'static [&'static str] {
            &[]
        }
        fn lookup_caller(&self, _: &Env) -> Option<CallerIdentity> {
            None
        }
    }
    impl RuntimeAdapter for RecordingAdapter {
        fn runtime_name(&self) -> &'static str {
            "t3"
        }
        fn provider_snapshot(&self, _: &Home) -> Result<ProviderSnapshot, RuntimeError> {
            Err(RuntimeError::Refused("stub".into()))
        }
        fn selection_realization(&self, _: SelectionOperation) -> String {
            "stub".into()
        }
        fn native_selection(&self, s: &AgentSelection) -> AgentSelection {
            s.clone()
        }
        fn launch_scope(&self, _: &Home) -> String {
            "stub".into()
        }
        fn resolve_launch(
            &self,
            r: &RuntimeStart,
            _: Option<&SessionRef>,
        ) -> Result<RuntimeStart, RuntimeError> {
            let mut out = r.clone();
            if let Some(n) = out.native_launch.as_mut() {
                n.project_id = "proj-1".into();
            }
            Ok(out)
        }
        fn accepted_start(&self, _: &RuntimeStart) -> Result<bool, RuntimeError> {
            Ok(false)
        }
        fn create_thread(
            &self,
            request: &RuntimeStart,
            files: &[TurnFile],
        ) -> Result<SessionRef, RuntimeError> {
            self.created_files.lock().unwrap().push(files.to_vec());
            let mut fail = self.fail_first_create.lock().unwrap();
            if *fail {
                *fail = false;
                return Err(RuntimeError::Unavailable {
                    cause: NativeCause::Unrecognized,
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
            Ok(ExecutionRootStatus {
                project_id: Some("proj-1".into()),
                created: false,
            })
        }
        fn delivery_realization(&self) -> DeliveryRealization {
            DeliveryRealization::Queued
        }
        fn supports(&self, _: Capability) -> bool {
            true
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
            files: &[TurnFile],
            before_frame: &mut (dyn FnMut() -> Result<(), RuntimeError> + Send),
        ) -> Result<(), DispatchError> {
            self.dispatched_files.lock().unwrap().push(files.to_vec());
            before_frame().map_err(DispatchError::BeforeFrame)?;
            Ok(())
        }
        fn send(&self, _: &SessionRef, _: &str) -> Result<(), RuntimeError> {
            Ok(())
        }
        fn read_state(&self, session: &SessionRef) -> Result<Thread, RuntimeError> {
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
                project_id: Some("proj-1".into()),
                title: Some("Acme".into()),
                semantic_key: None,
                lifecycle: instrukt_runtime::ThreadLifecycle::from_observation(
                    state, presence, None,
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
                native_details: serde_json::Value::Null,
            })
        }
        fn read_conversation(&self, s: &SessionRef) -> Result<RuntimeConversation, RuntimeError> {
            Ok(RuntimeConversation {
                session: s.clone(),
                messages: Vec::new(),
                limit: 0,
                bounded: false,
            })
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
        adapter: RecordingAdapter,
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
            instrukt_core::git::run(&company_dir, ["commit", "--quiet", "-m", "init company"])
                .unwrap();
            instrukt_core::fsx::write(
                home.index_file(),
                "schema_version: 3\nsnippets:\n- id: company/procedure/assistance\n  description: Assist.\n  type: procedure\n  scope: global\n  domain: company\n  path: company/procedure/assistance.md\n  source_project: demo\n  role: company-agent\n",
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
            let adapter = RecordingAdapter {
                fail_first_create: Mutex::new(fail_first_create),
                presence: Mutex::new((Presence::Present, SessionState::InputReady)),
                created_files: Mutex::new(Vec::new()),
                dispatched_files: Mutex::new(Vec::new()),
                next_session: Mutex::new(None),
            };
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
        let db = StateDb::open(&f.home).unwrap();
        let stored_req: String = db
            .conn()
            .query_row(
                "SELECT request FROM connected_conversations WHERE company='acme' AND connector='slack' AND conversation='D1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!stored_req.contains("SECRET_COMPANY_PDF_CONTENT"));
    }

    #[tokio::test]
    async fn dispatch_returns_receiver_changed_when_unbound_binding_acquires_session_after_framing()
    {
        let f = Fixture::new(false).await;
        let new_session: SessionRef = "t3:s-successor".parse().unwrap();
        super::super::_store::set_binding_session(&f.state, &f.binding, &new_session, false)
            .unwrap();
        let step = dispatch_once_blocking(&f.delivery_ctx());
        assert!(matches!(step, DispatchStep::ReceiverChanged));
        assert!(f.adapter.created_files.lock().unwrap().is_empty());
        assert!(f.adapter.dispatched_files.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn dispatch_returns_receiver_changed_when_binding_switches_session_after_framing() {
        let mut f = Fixture::new(false).await;
        let new_session: SessionRef = "t3:s-successor".parse().unwrap();
        super::super::_store::set_binding_session(&f.state, &f.binding, &new_session, false)
            .unwrap();
        f.binding.session = Some("t3:s-old".parse().unwrap());
        let step = dispatch_once_blocking(&f.delivery_ctx());
        assert!(matches!(step, DispatchStep::ReceiverChanged));
        assert!(f.adapter.created_files.lock().unwrap().is_empty());
        assert!(f.adapter.dispatched_files.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn enriched_display_replaces_connector_fallback_title() {
        let f = Fixture::new(false).await;
        let read_title = || -> Option<String> {
            let db = StateDb::open(&f.home).unwrap();
            db.conn()
                .query_row(
                    "SELECT display_title FROM connected_conversations WHERE company='acme' AND connector='slack' AND conversation='D1'",
                    [],
                    |r| r.get(0),
                )
                .unwrap()
        };
        assert_eq!(read_title().as_deref(), Some("acme · Slack thread"));

        let enriched = Captured {
            display: Some(instrukt_connector::ConversationDisplay::Direct(
                "Ada".into(),
            )),
            fallback_label: Some("Slack thread".into()),
            text: f.incoming.text.clone(),
            accompanying: Default::default(),
            attachments: None,
        };
        let _ =
            frame_delivery(&f.state, &f.binding, &f.incoming, &f.sender, &enriched, &[]).unwrap();
        assert_eq!(read_title().as_deref(), Some("acme · DM with Ada"));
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
}
