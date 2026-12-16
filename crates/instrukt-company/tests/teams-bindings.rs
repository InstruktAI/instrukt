//! Integration tests for push connector binding isolation, persisted reply-reference
//! resolution, registration-partitioned turn pruning, personal sign-in reference
//! lookup, and mid-reply registration rotation against SQLite `state/instrukt.db`.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use instrukt_company::RegisteredKind;
use instrukt_company::conversations::{
    ConversationBinding, ConversationError, DispatchedTurn, ExplicitReply, TurnKey,
    company_owned_turns_sql, current_push_registration_from_home, ensure_binding, load_turn,
    mark_settled, provider_conversation, prune_settled_turns, record_dispatched,
    record_waiting_failure, resolve_persisted_reply_reference, resolve_personal_reply_reference,
    send_explicit_reply, set_binding_session, storage_conversation, validate_target_conversation,
    verify_binding_registration,
};
use instrukt_connector::{
    Admission, AnswerError, AnswerReceipt, CallMode, CapturedSource, Connector, ConnectorError,
    ContextSelector, Declaration, Declared, Field, IdentifierFormat, Inbox, Kind, Limits, Place,
    PostOrigin, REPLY_REFERENCE_VERSION, ReplyReferenceEnvelope, RequestContext, Rule,
    SecretResolver, Transport,
};
use instrukt_core::config::{
    AgentSelection, COMPANY_DOCUMENT, COMPANY_SCHEMA_VERSION, Env, GLOBAL_SCHEMA_VERSION,
    NativeCapabilities, RuntimeDeclaration, SessionScope, install_connector_declarations,
    install_runtime_declarations,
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
use jiff::{SignedDuration, Timestamp};
use tokio::sync::watch;

type TestResult = Result<(), Box<dyn Error>>;

const REG_A: &str = "teams_test:app_id=app-1&tenant_id=tenant-1";
const REG_B: &str = "teams_test:app_id=app-2&tenant_id=tenant-1";

static ROTATING_PIECES_SENT: AtomicUsize = AtomicUsize::new(0);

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
    turn_files: None,
    shipped_yaml: "",
    legacy_history_normalizer: None,
};
static TEST_RUNTIMES: [&RuntimeDeclaration; 1] = [&TEST_RUNTIME];

const PUSH_FIELDS: &[Field] = &[
    Field {
        name: "tenant_id",
        rule: Rule::Identifier {
            required: true,
            default: None,
            format: IdentifierFormat::Plain,
            meaning: "tenant id",
        },
    },
    Field {
        name: "app_id",
        rule: Rule::Identifier {
            required: true,
            default: None,
            format: IdentifierFormat::Plain,
            meaning: "app id",
        },
    },
];
const PUSH_REG_FIELDS: &[&str] = &["tenant_id", "app_id"];
static TEAMS_TEST_DECL: Declaration = Declaration {
    key: "teams_test",
    transport: Transport::Push {
        registration_fields: PUSH_REG_FIELDS,
    },
    message_chars: 3_500,
    fields: PUSH_FIELDS,
    setup: "",
    manifest: None,
};
static TEST_CONNECTORS: [&Declaration; 1] = [&TEAMS_TEST_DECL];

fn install_declarations() {
    install_runtime_declarations(&TEST_RUNTIMES);
    install_connector_declarations(&TEST_CONNECTORS);
}

fn make_envelope(
    reg: &str,
    conv: &str,
    at: Timestamp,
    dest: &str,
) -> Result<String, Box<dyn Error>> {
    Ok(serde_json::to_string(&ReplyReferenceEnvelope {
        version: REPLY_REFERENCE_VERSION,
        registration: reg.to_owned(),
        conversation: conv.to_owned(),
        activity_at: at,
        destination: dest.to_owned(),
    })?)
}

fn write_teams_home_with_route(
    home: &Home,
    company: &ProjectSlug,
    route_tenant: &str,
    route_app: &str,
    company_tenant: &str,
    company_app: &str,
) -> TestResult {
    fsx::create_dir_all(home.state_dir())?;
    let comp = instrukt_core::machine::machine_id(home)?;
    fsx::write(
        home.global_config(),
        format!(
            concat!(
                "schema_version: {g}\n",
                "runner:\n",
                "  runtime: t3\n",
                "nats:\n",
                "  local:\n",
                "    url: nats://127.0.0.1:4222\n",
                "ingress:\n",
                "  computer: {comp}\n",
                "  url: https://ingress.example.test\n",
                "  port: 8443\n",
                "  conversations:\n",
                "    acme-teams:\n",
                "      kind: teams_test\n",
                "      company: {company}\n",
                "      connector: teams\n",
                "      computer: {comp}\n",
                "      registration:\n",
                "        tenant_id: {route_tenant}\n",
                "        app_id: {route_app}\n",
            ),
            g = GLOBAL_SCHEMA_VERSION,
            comp = comp.as_str(),
            company = company,
            route_tenant = route_tenant,
            route_app = route_app,
        ),
    )?;
    fsx::write(
        home.index_file(),
        "schema_version: 3\nsnippets:\n- id: company/procedure/assistance\n  description: Assist.\n  type: procedure\n  scope: global\n  domain: company\n  path: company/procedure/assistance.md\n  source_project: demo\n  role: company-agent\n",
    )?;
    let dir = home.company_dir(company);
    fsx::create_dir_all(&dir)?;
    fsx::write(
        dir.join(COMPANY_DOCUMENT),
        format!(
            concat!(
                "schema_version: {c}\n",
                "company: {company}\n",
                "connectors:\n",
                "  teams:\n",
                "    kind: teams_test\n",
                "    handle: '@office'\n",
                "    tenant_id: {company_tenant}\n",
                "    app_id: {company_app}\n",
            ),
            c = COMPANY_SCHEMA_VERSION,
            company = company,
            company_tenant = company_tenant,
            company_app = company_app,
        ),
    )?;
    let secrets_path = dir.join("secrets.env");
    fsx::write(&secrets_path, "TEAMS_SECRET=test-secret\n")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fsx::set_permissions(&secrets_path, std::fs::Permissions::from_mode(0o600))?;
    }
    if !dir.join(".git").exists() {
        instrukt_core::git::run(&dir, ["init", "--quiet", "--initial-branch=main"])?;
        instrukt_core::git::run(&dir, ["config", "user.name", "Test"])?;
        instrukt_core::git::run(&dir, ["config", "user.email", "test@example.test"])?;
    }
    instrukt_core::git::run(&dir, ["add", COMPANY_DOCUMENT])?;
    instrukt_core::git::run(
        &dir,
        ["commit", "--quiet", "--allow-empty", "-m", "update company"],
    )?;
    Ok(())
}

fn init_home_with_teams(
    tenant_id: &str,
    app_id: &str,
) -> Result<(tempfile::TempDir, Home, ProjectSlug), Box<dyn Error>> {
    install_declarations();
    let root = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(root.path().to_path_buf());
    let acme = ProjectSlug::parse("acme")?;
    write_teams_home_with_route(&home, &acme, tenant_id, app_id, tenant_id, app_id)?;
    Ok((root, home, acme))
}

fn record_turn(
    state: &RunnerState,
    key: &TurnKey<'_>,
    sender: &str,
    is_direct: bool,
    command_id: &str,
    reply_reference: Option<&str>,
    now: Timestamp,
) -> TestResult {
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
            reply_reference,
            now,
        },
    )?;
    Ok(())
}

#[test]
fn current_push_registration_from_home_honors_configuration_route_withholding() -> TestResult {
    install_declarations();
    let root = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(root.path().to_path_buf());
    let acme = ProjectSlug::parse("acme")?;

    // Conflicting registration between global route and company.yaml is withheld by admission.
    write_teams_home_with_route(&home, &acme, "tenant-a", "app-a", "tenant-a", "app-b")?;
    let res = current_push_registration_from_home(&home, &acme, "teams");
    assert!(matches!(res, Err(ConversationError::Refused(_))));
    Ok(())
}

#[test]
fn same_name_connector_replacement_isolates_both_scopes_and_blocks_former_binding() -> TestResult {
    let (_root, home, acme) = init_home_with_teams("tenant-a", "app-a")?;
    let state = RunnerState::new(&home);
    let role = RoleName::parse("company-agent")?;
    let reg_a =
        current_push_registration_from_home(&home, &acme, "teams")?.ok_or("expected push reg a")?;
    let conv_a = storage_conversation("19:chat@thread.v2", Some(&reg_a))?;
    assert_eq!(provider_conversation(&conv_a), "19:chat@thread.v2");

    let b_conv_a = ensure_binding(
        &state,
        &acme,
        "teams",
        &conv_a,
        Some(&reg_a),
        &role,
        SessionScope::Conversation,
    )?;
    let b_co_a = ensure_binding(
        &state,
        &acme,
        "teams",
        &conv_a,
        Some(&reg_a),
        &role,
        SessionScope::Company,
    )?;
    let sess_conv_a: SessionRef = "t3:sess-conv-a".parse()?;
    let sess_co_a: SessionRef = "t3:sess-co-a".parse()?;
    set_binding_session(&state, &b_conv_a, &sess_conv_a, false)?;
    set_binding_session(&state, &b_co_a, &sess_co_a, false)?;

    write_teams_home_with_route(&home, &acme, "tenant-a", "app-b", "tenant-a", "app-b")?;
    let reg_b =
        current_push_registration_from_home(&home, &acme, "teams")?.ok_or("expected push reg b")?;
    assert_ne!(reg_a, reg_b);
    let conv_b = storage_conversation("19:chat@thread.v2", Some(&reg_b))?;
    assert_ne!(conv_a, conv_b);

    let b_conv_b = ensure_binding(
        &state,
        &acme,
        "teams",
        &conv_b,
        Some(&reg_b),
        &role,
        SessionScope::Conversation,
    )?;
    let b_co_b = ensure_binding(
        &state,
        &acme,
        "teams",
        &conv_b,
        Some(&reg_b),
        &role,
        SessionScope::Company,
    )?;
    assert!(b_conv_b.session.is_none());
    assert!(b_co_b.session.is_none());
    assert_ne!(b_conv_a.semantic_key, b_conv_b.semantic_key);
    assert_ne!(b_co_a.semantic_key, b_co_b.semantic_key);
    assert_ne!(b_co_a.conversation, b_co_b.conversation);

    assert!(verify_binding_registration(&b_conv_a.conversation, Some(&reg_b)).is_err());
    assert!(verify_binding_registration(&b_co_a.conversation, Some(&reg_b)).is_err());
    assert!(verify_binding_registration(&b_conv_b.conversation, Some(&reg_b)).is_ok());
    assert!(verify_binding_registration(&b_co_b.conversation, Some(&reg_b)).is_ok());

    let co_b_binding = ConversationBinding {
        company: acme.clone(),
        connector: "teams".into(),
        conversation: b_co_b.conversation.clone(),
        role: role.clone(),
        session_scope: SessionScope::Company,
    };
    assert!(validate_target_conversation(&home, &co_b_binding, Some(&conv_a)).is_err());
    assert!(
        validate_target_conversation(&home, &co_b_binding, Some("19:chat@thread.v2")).is_err(),
        "unseen conversation in reg_b must not inherit reg_a turns"
    );

    let now: Timestamp = "2026-12-01T10:00:00Z".parse()?;
    let env_a = make_envelope(
        &reg_a,
        "19:chat@thread.v2",
        now,
        "{\"serviceUrl\":\"https://smba.trafficmanager.net/emea/\"}",
    )?;
    let k_a1 = TurnKey {
        company: &acme,
        connector: "teams",
        conversation: &conv_a,
        message: "m-a1",
    };
    record_turn(&state, &k_a1, "oid-1", false, "cmd-a1", Some(&env_a), now)?;

    assert!(
        resolve_persisted_reply_reference(&home, &acme, "teams", &conv_a, None, &reg_b).is_err()
    );
    assert!(
        resolve_persisted_reply_reference(&home, &acme, "teams", &conv_b, None, &reg_b).is_err()
    );

    let owned_by_b: i64 = state
        .read(|conn, path| {
            let sql = format!(
                "SELECT COUNT(*) FROM conversation_turns ct WHERE ct.company='acme' AND ct.connector='teams' AND {}",
                company_owned_turns_sql("ct", "?1")
            );
            conn.query_row(&sql, [b_co_b.conversation.as_str()], |r| r.get(0))
                .map_err(instrukt_runner::state::sql(path))
        })?
        .ok_or("missing row")?;
    assert_eq!(owned_by_b, 0);
    Ok(())
}

#[test]
fn region_change_preserves_identity_and_selects_latest_immutable_activity() -> TestResult {
    let (_root, home, acme) = init_home_with_teams("tenant-a", "app-a")?;
    let state = RunnerState::new(&home);
    let role = RoleName::parse("company-agent")?;
    let reg =
        current_push_registration_from_home(&home, &acme, "teams")?.ok_or("expected push reg")?;
    let conv = storage_conversation("19:room@thread.v2", Some(&reg))?;
    let b1 = ensure_binding(
        &state,
        &acme,
        "teams",
        &conv,
        Some(&reg),
        &role,
        SessionScope::Conversation,
    )?;

    let t1: Timestamp = "2026-12-01T10:00:00Z".parse()?;
    let t2: Timestamp = "2026-12-01T10:05:00Z".parse()?;
    let t3_settle: Timestamp = "2026-12-01T10:10:00Z".parse()?;
    let t4_fail: Timestamp = "2026-12-01T10:20:00Z".parse()?;

    let ref_emea = make_envelope(
        &reg,
        "19:room@thread.v2",
        t1,
        "{\"serviceUrl\":\"https://smba.trafficmanager.net/emea/\"}",
    )?;
    let ref_amer = make_envelope(
        &reg,
        "19:room@thread.v2",
        t2,
        "{\"serviceUrl\":\"https://smba.trafficmanager.net/amer/\"}",
    )?;

    let k1 = TurnKey {
        company: &acme,
        connector: "teams",
        conversation: &conv,
        message: "m1",
    };
    let k2 = TurnKey {
        company: &acme,
        connector: "teams",
        conversation: &conv,
        message: "m2",
    };
    record_turn(&state, &k1, "oid-1", false, "cmd-1", Some(&ref_emea), t1)?;
    record_turn(&state, &k2, "oid-2", false, "cmd-2", Some(&ref_amer), t2)?;

    mark_settled(&state, &k1, None, t3_settle)?;
    let k_wait = TurnKey {
        company: &acme,
        connector: "teams",
        conversation: &conv,
        message: "m-wait",
    };
    record_waiting_failure(&state, &k_wait, "oid-3", false, "transient", t4_fail)?;

    assert_eq!(
        resolve_persisted_reply_reference(&home, &acme, "teams", &conv, Some("m1"), &reg)?,
        ref_emea
    );
    assert_eq!(
        resolve_persisted_reply_reference(&home, &acme, "teams", &conv, None, &reg)?,
        ref_amer
    );

    let b2 = ensure_binding(
        &state,
        &acme,
        "teams",
        &conv,
        Some(&reg),
        &role,
        SessionScope::Conversation,
    )?;
    assert_eq!(b1.semantic_key, b2.semantic_key);
    Ok(())
}

#[test]
fn persisted_reply_reference_accepts_identical_tie_and_refuses_distinct_destination_tie()
-> TestResult {
    let (_root, home, acme) = init_home_with_teams("tenant-a", "app-a")?;
    let state = RunnerState::new(&home);
    let reg =
        current_push_registration_from_home(&home, &acme, "teams")?.ok_or("expected push reg")?;
    let conv = storage_conversation("19:room@thread.v2", Some(&reg))?;
    let t2: Timestamp = "2026-12-01T10:05:00Z".parse()?;

    let ref_amer = make_envelope(
        &reg,
        "19:room@thread.v2",
        t2,
        "{\"serviceUrl\":\"https://smba.trafficmanager.net/amer/\"}",
    )?;
    let ref_apac = make_envelope(
        &reg,
        "19:room@thread.v2",
        t2,
        "{\"serviceUrl\":\"https://smba.trafficmanager.net/apac/\"}",
    )?;

    let k1 = TurnKey {
        company: &acme,
        connector: "teams",
        conversation: &conv,
        message: "m1",
    };
    let k2 = TurnKey {
        company: &acme,
        connector: "teams",
        conversation: &conv,
        message: "m2",
    };
    record_turn(&state, &k1, "oid-1", false, "cmd-1", Some(&ref_amer), t2)?;
    record_turn(&state, &k2, "oid-2", false, "cmd-2", Some(&ref_amer), t2)?;
    assert_eq!(
        resolve_persisted_reply_reference(&home, &acme, "teams", &conv, None, &reg)?,
        ref_amer
    );

    let k3 = TurnKey {
        company: &acme,
        connector: "teams",
        conversation: &conv,
        message: "m3",
    };
    record_turn(&state, &k3, "oid-3", false, "cmd-3", Some(&ref_apac), t2)?;
    let res = resolve_persisted_reply_reference(&home, &acme, "teams", &conv, None, &reg);
    assert!(matches!(res, Err(ConversationError::Refused(_))));
    Ok(())
}

#[test]
fn prune_settled_turns_partitions_by_registration_and_only_marks_matching_binding() -> TestResult {
    let (_root, home, acme) = init_home_with_teams("tenant-a", "app-a")?;
    let state = RunnerState::new(&home);
    let role = RoleName::parse("company-agent")?;
    let reg_a = "teams_test:app_id=app-a&tenant_id=tenant-a";
    let reg_b = "teams_test:app_id=app-b&tenant_id=tenant-a";
    let conv_a = storage_conversation("19:room@thread.v2", Some(reg_a))?;
    let conv_b = storage_conversation("19:room@thread.v2", Some(reg_b))?;

    let b_co_a = ensure_binding(
        &state,
        &acme,
        "teams",
        &conv_a,
        Some(reg_a),
        &role,
        SessionScope::Company,
    )?;
    let b_co_b = ensure_binding(
        &state,
        &acme,
        "teams",
        &conv_b,
        Some(reg_b),
        &role,
        SessionScope::Company,
    )?;

    let now: Timestamp = "2026-12-25T10:00:00Z".parse()?;
    let old = now - SignedDuration::from_hours(40 * 24);
    let recent = now - SignedDuration::from_hours(2 * 24);

    let k_old_a = TurnKey {
        company: &acme,
        connector: "teams",
        conversation: &conv_a,
        message: "m-old-a",
    };
    record_turn(&state, &k_old_a, "oid-1", false, "cmd-old-a", None, old)?;
    mark_settled(&state, &k_old_a, None, old)?;

    let k_recent_b = TurnKey {
        company: &acme,
        connector: "teams",
        conversation: &conv_b,
        message: "m-recent-b",
    };
    record_turn(
        &state,
        &k_recent_b,
        "oid-2",
        false,
        "cmd-recent-b",
        None,
        recent,
    )?;
    mark_settled(&state, &k_recent_b, None, recent)?;

    let deleted = prune_settled_turns(&home, now)?;
    assert_eq!(deleted, 1);

    let pruned_flags: (i32, i32) = state
        .read(|conn, path| {
            let a: i32 = conn
                .query_row(
                    "SELECT turns_pruned FROM connected_conversations WHERE company='acme' AND connector='teams' AND conversation=?1",
                    [b_co_a.conversation.as_str()],
                    |r| r.get(0),
                )
                .map_err(instrukt_runner::state::sql(path))?;
            let b: i32 = conn
                .query_row(
                    "SELECT turns_pruned FROM connected_conversations WHERE company='acme' AND connector='teams' AND conversation=?1",
                    [b_co_b.conversation.as_str()],
                    |r| r.get(0),
                )
                .map_err(instrukt_runner::state::sql(path))?;
            Ok((a, b))
        })?
        .ok_or("missing flags")?;
    assert_eq!(pruned_flags, (1, 0));
    Ok(())
}

#[test]
fn personal_reply_reference_ignores_shared_conversations_and_other_registrations() -> TestResult {
    install_declarations();
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    let state = RunnerState::new(&home);
    let company = ProjectSlug::parse("acme")?;
    let t2: Timestamp = "2026-12-10T10:05:00Z".parse()?;

    let shared_conv = storage_conversation("19:group@thread.v2", Some(REG_A))?;
    let shared_ref = make_envelope(REG_A, "19:group@thread.v2", t2, "{\"kind\":\"group_chat\"}")?;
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
        Some(&shared_ref),
        t2,
    )?;
    assert_eq!(
        resolve_personal_reply_reference(&home, &company, "teams", "user-ada", REG_A)?,
        None,
        "shared conversation must never satisfy personal sign-in destination"
    );

    let dm_b_conv = storage_conversation("a:dm-ada-b", Some(REG_B))?;
    let dm_b_ref = make_envelope(
        REG_B,
        "a:dm-ada-b",
        t2,
        "{\"kind\":\"personal\",\"reg\":\"b\"}",
    )?;
    let k_b = TurnKey {
        company: &company,
        connector: "teams",
        conversation: &dm_b_conv,
        message: "m-dm-b",
    };
    record_turn(&state, &k_b, "user-ada", true, "cmd-b", Some(&dm_b_ref), t2)?;
    assert_eq!(
        resolve_personal_reply_reference(&home, &company, "teams", "user-ada", REG_A)?,
        None
    );
    Ok(())
}

#[test]
fn personal_reply_reference_selects_latest_direct_turn_and_refuses_ambiguous_ties() -> TestResult {
    install_declarations();
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    let state = RunnerState::new(&home);
    let company = ProjectSlug::parse("acme")?;
    let t1: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let t2: Timestamp = "2026-12-10T10:05:00Z".parse()?;

    let dm_a_conv = storage_conversation("a:dm-ada", Some(REG_A))?;
    let dm_a_old = make_envelope(REG_A, "a:dm-ada", t1, "{\"kind\":\"personal\",\"v\":1}")?;
    let dm_a_new = make_envelope(REG_A, "a:dm-ada", t2, "{\"kind\":\"personal\",\"v\":2}")?;
    let k_old = TurnKey {
        company: &company,
        connector: "teams",
        conversation: &dm_a_conv,
        message: "m-old",
    };
    let k_new = TurnKey {
        company: &company,
        connector: "teams",
        conversation: &dm_a_conv,
        message: "m-new",
    };
    record_turn(
        &state,
        &k_old,
        "user-ada",
        true,
        "cmd-1",
        Some(&dm_a_old),
        t1,
    )?;
    record_turn(
        &state,
        &k_new,
        "user-ada",
        true,
        "cmd-2",
        Some(&dm_a_new),
        t2,
    )?;

    assert_eq!(
        resolve_personal_reply_reference(&home, &company, "teams", "user-ada", REG_A)?.as_deref(),
        Some(dm_a_new.as_str())
    );
    assert_eq!(
        resolve_personal_reply_reference(&home, &company, "teams", "user-bram", REG_A)?,
        None
    );

    let dm_a_tie = make_envelope(REG_A, "a:dm-ada", t2, "{\"kind\":\"personal\",\"v\":3}")?;
    let k_tie = TurnKey {
        company: &company,
        connector: "teams",
        conversation: &dm_a_conv,
        message: "m-tie",
    };
    record_turn(
        &state,
        &k_tie,
        "user-ada",
        true,
        "cmd-3",
        Some(&dm_a_tie),
        t2,
    )?;
    let res = resolve_personal_reply_reference(&home, &company, "teams", "user-ada", REG_A);
    assert!(matches!(res, Err(ConversationError::Refused(_))));
    Ok(())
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
            write_teams_home_with_route(
                &home,
                &self.company,
                "tenant-1",
                "app-2",
                "tenant-1",
                "app-2",
            )
            .map_err(|err| AnswerError {
                cause: err.to_string(),
            })?;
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

#[async_trait]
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
    _mode: CallMode,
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
fn explicit_reply_stops_between_pieces_when_registration_changes_and_does_not_settle() -> TestResult
{
    install_declarations();
    ROTATING_PIECES_SENT.store(0, Ordering::SeqCst);

    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    let company = ProjectSlug::parse("acme")?;
    write_teams_home_with_route(&home, &company, "tenant-1", "app-1", "tenant-1", "app-1")?;
    let reg_a =
        current_push_registration_from_home(&home, &company, "teams")?.ok_or("expected reg a")?;

    let state = RunnerState::new(&home);
    let now: Timestamp = "2026-12-10T10:00:00Z".parse()?;
    let storage_conv = storage_conversation("a:dm-ada", Some(&reg_a))?;
    let caller: SessionRef = "t3:sess-1".parse()?;
    let role = RoleName::parse("company-agent")?;
    let binding = ensure_binding(
        &state,
        &company,
        "teams",
        &storage_conv,
        Some(&reg_a),
        &role,
        SessionScope::Conversation,
    )?;
    set_binding_session(&state, &binding, &caller, false)?;

    let reply_ref = make_envelope(&reg_a, "a:dm-ada", now, "{\"kind\":\"personal\"}")?;
    let turn_key = TurnKey {
        company: &company,
        connector: "teams",
        conversation: &storage_conv,
        message: "m-1",
    };
    record_turn(
        &state,
        &turn_key,
        "user-ada",
        true,
        "cmd-1",
        Some(&reply_ref),
        now,
    )?;

    let decl = instrukt_core::config::connector_declaration("teams_test").ok_or("missing decl")?;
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
                    run_id: RunId::parse("run-1")?,
                    input_id: Some(InputId::parse("cmd-1")?),
                    started_at: now,
                    opening_input: instrukt_runner::runtime::OpeningInput::Unavailable,
                }),
            )?,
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

    let res = send_explicit_reply(ExplicitReply {
        home: &home,
        caller: &caller,
        adapter: &adapter,
        builders: &builders,
        env_lookup: &env_lookup,
        meter: &CallMeter::new(),
        requested_conversation: None,
        text: "firstpiece secondpiece 3rd",
        now,
    });
    assert!(
        matches!(&res, Err(ConversationError::Refused(msg)) if msg.contains("registration changed")),
        "unexpected result: {res:?}"
    );
    assert_eq!(
        ROTATING_PIECES_SENT.load(Ordering::SeqCst),
        1,
        "must stop immediately before posting piece 2"
    );
    let turn = load_turn(&state, &turn_key)?.ok_or("turn missing")?;
    assert!(
        turn.replied_at.is_none(),
        "partial failed reply must NOT settle turn"
    );
    Ok(())
}
