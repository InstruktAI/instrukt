//! Integration tests for global inbound conversation routes
//! (`ingress.conversations`) and push connector `IdentifierFormat` validation.

mod common;

use std::error::Error;

use instrukt_connector::{Declaration, Field, IdentifierFormat, Rule, Transport};
use instrukt_core::config::{
    Admitted, COMPANY_DOCUMENT, COMPANY_SCHEMA_VERSION, ConfigError, Configuration, Env,
    FindingKind, GLOBAL_SCHEMA_VERSION, Layer, NativeCapabilities, RuntimeDeclaration,
    SecretSource, install_connector_declarations, install_runtime_declarations, patch, revision,
    set_secret_in, validate,
};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use serde_yaml_ng::Value;

type TestResult = Result<(), Box<dyn Error>>;

const INGRESS_ID: &str = "0123456789abcdef0123456789abcdef";
const DEST_ID: &str = "fedcba9876543210fedcba9876543210";
const XKEY_PUB_A: &str = "XAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const XKEY_PUB_B: &str = "XBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
const XKEY_PUB_C: &str = "XCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC";
const TENANT_GUID: &str = "11111111-1111-1111-1111-111111111111";
const APP_GUID: &str = "22222222-2222-2222-2222-222222222222";
const OTHER_APP_GUID: &str = "99999999-9999-9999-9999-999999999999";
const GROUP_A: &str = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
const GROUP_B: &str = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb";

fn install_fixtures() {
    static SLACK_DECL: Declaration = Declaration {
        key: "slack",
        transport: Transport::Connection,
        message_chars: 12_000,
        setup: "Create the Slack app from the manifest below.",
        manifest: Some("display_information:\n  name: office\n"),
        fields: &[
            Field {
                name: "app_token",
                rule: Rule::SecretReference {
                    required: true,
                    source: "Slack app-level token",
                },
            },
            Field {
                name: "bot_token",
                rule: Rule::SecretReference {
                    required: true,
                    source: "Slack bot token",
                },
            },
        ],
    };
    static PUSH_DECL: Declaration = Declaration {
        key: "push_fixture",
        transport: Transport::Push {
            registration_fields: &["tenant_id", "app_id"],
            supports_handshake: false,
            verification_secrets: &[],
        },
        message_chars: 4_000,
        setup: "Register a push app and route its endpoint.",
        manifest: None,
        fields: &[
            Field {
                name: "tenant_id",
                rule: Rule::Identifier {
                    required: true,
                    default: None,
                    format: IdentifierFormat::Guid,
                    meaning: "tenant identifier",
                },
            },
            Field {
                name: "app_id",
                rule: Rule::Identifier {
                    required: true,
                    default: None,
                    format: IdentifierFormat::Guid,
                    meaning: "application identifier",
                },
            },
            Field {
                name: "app_secret",
                rule: Rule::SecretReference {
                    required: true,
                    source: "the application client secret",
                },
            },
            Field {
                name: "admin_group_ids",
                rule: Rule::IdentifierSet {
                    required: false,
                    format: IdentifierFormat::Guid,
                    meaning: "security group object IDs designating company administrators",
                },
            },
            Field {
                name: "admin_role_scope",
                rule: Rule::Identifier {
                    required: false,
                    default: Some("/"),
                    format: IdentifierFormat::DirectoryScope,
                    meaning: "directory scope for active role assignments; `/` when omitted",
                },
            },
            Field {
                name: "sharepoint_origin",
                rule: Rule::Identifier {
                    required: false,
                    default: None,
                    format: IdentifierFormat::HttpsOrigin {
                        allowed_host_suffixes: &["sharepoint.com"],
                    },
                    meaning: "approved SharePoint HTTPS origin",
                },
            },
        ],
    };
    static SECRET_PUSH_DECL: Declaration = Declaration {
        key: "secret_push_fixture",
        transport: Transport::Push {
            registration_fields: &["phone_number_id"],
            supports_handshake: true,
            verification_secrets: &["app_secret", "verify_token"],
        },
        message_chars: 4_096,
        setup: "Register a secret-verified push webhook.",
        manifest: None,
        fields: &[
            Field {
                name: "phone_number_id",
                rule: Rule::Identifier {
                    required: true,
                    default: None,
                    format: IdentifierFormat::AsciiDigits { min: 1, max: 32 },
                    meaning: "phone number identifier",
                },
            },
            Field {
                name: "api_version",
                rule: Rule::Identifier {
                    required: false,
                    default: Some("v22.0"),
                    format: IdentifierFormat::MajorMinorVersion,
                    meaning: "Graph API version segment",
                },
            },
            Field {
                name: "access_token",
                rule: Rule::SecretReference {
                    required: true,
                    source: "posting token",
                },
            },
            Field {
                name: "app_secret",
                rule: Rule::SecretReference {
                    required: true,
                    source: "webhook HMAC secret",
                },
            },
            Field {
                name: "verify_token",
                rule: Rule::SecretReference {
                    required: true,
                    source: "webhook handshake token",
                },
            },
        ],
    };
    static CONNECTORS: [&Declaration; 3] = [&SLACK_DECL, &PUSH_DECL, &SECRET_PUSH_DECL];
    install_connector_declarations(&CONNECTORS);

    static RUNTIME_FIXTURE: RuntimeDeclaration = RuntimeDeclaration {
        name: "t3",
        purges_threads: false,
        worktree_create: true,
        worktree_attach: true,
        cold_text_source: true,
        link: false,
        notify: false,
        unattended_agent_selection: false,
        native_capabilities: NativeCapabilities {
            shared_delegation: true,
            worktree_attach: true,
            agent_selection: true,
        },
        turn_files: None,
        shipped_yaml: "\
runtimes:
  t3:
    prepare_workspace: fixture prepare_workspace
    open_pull_request: fixture open_pull_request
    dispatch: fixture dispatch
    message_child: fixture message_child
    message_peer: fixture message_peer
    read_thread: fixture read_thread
    inspect_thread: fixture inspect_thread
    reply: fixture reply
    ask_human: fixture ask_human
",
        legacy_history_normalizer: None,
    };
    static RUNTIMES: [&RuntimeDeclaration; 1] = [&RUNTIME_FIXTURE];
    install_runtime_declarations(&RUNTIMES);
}

fn setup_home(
    machine_id: &str,
    global_yaml: &str,
) -> Result<(tempfile::TempDir, Home), Box<dyn Error>> {
    install_fixtures();
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    fsx::create_dir_all(home.root())?;
    if let Some(parent) = home.machine_id_file().parent() {
        fsx::create_dir_all(parent)?;
    }
    fsx::write(home.machine_id_file(), format!("{machine_id}\n"))?;
    fsx::write(home.global_config(), global_yaml)?;
    if let Some(parent) = home.index_file().parent() {
        fsx::create_dir_all(parent)?;
    }
    let index_version = instrukt_core::index::GlobalIndex::default().schema_version;
    fsx::write(
        home.index_file(),
        format!(
            "schema_version: {index_version}\nsnippets:\n- id: company/procedure/assistance\n  description: Assist.\n  type: procedure\n  scope: global\n  domain: company\n  path: company/procedure/assistance.md\n  source_project: demo\n  role: company-agent\n"
        ),
    )?;
    Ok((dir, home))
}

fn commit_company(home: &Home, slug: &str, company_yaml: &str) -> TestResult {
    let company_dir = home.company_dir(&ProjectSlug::parse(slug)?);
    fsx::create_dir_all(&company_dir)?;
    if !company_dir.join(".git").exists() {
        common::git(&company_dir, ["init", "--quiet", "--initial-branch=main"])?;
    }
    fsx::write(company_dir.join(COMPANY_DOCUMENT), company_yaml)?;
    fsx::write(
        company_dir.join(".gitignore"),
        "secrets.env\nprojects/\n.instrukt/\n",
    )?;
    common::git(&company_dir, ["add", COMPANY_DOCUMENT, ".gitignore"])?;
    common::git(&company_dir, ["commit", "--quiet", "-m", "company config"])?;
    Ok(())
}

fn global_with_local_route(extra_routes: &str) -> String {
    format!(
        concat!(
            "schema_version: {v}\n",
            "runner:\n",
            "  runtime: t3\n",
            "nats:\n",
            "  local: {{url: 'nats://127.0.0.1:4222', owned: true}}\n",
            "  seed: '${{NATS_SEED}}'\n",
            "ingress:\n",
            "  computer: '{ingress}'\n",
            "  port: 8787\n",
            "  url: 'https://ingress.example.test'\n",
            "  conversations:\n",
            "    route_acme_main:\n",
            "      kind: push_fixture\n",
            "      computer: '{ingress}'\n",
            "      company: acme\n",
            "      connector: push_fixture\n",
            "      registration:\n",
            "        tenant_id: '{tenant}'\n",
            "        app_id: '{app}'\n",
            "{extra}"
        ),
        v = GLOBAL_SCHEMA_VERSION,
        ingress = INGRESS_ID,
        tenant = TENANT_GUID,
        app = APP_GUID,
        extra = extra_routes,
    )
}

fn acme_company_yaml(app_id: &str, include_slack: bool) -> String {
    let slack = if include_slack {
        "  slack:\n    handle: '@office'\n    app_token: '${SLACK_APP}'\n    bot_token: '${SLACK_BOT}'\n"
    } else {
        ""
    };
    format!(
        concat!(
            "schema_version: {v}\n",
            "company: acme\n",
            "connectors:\n",
            "{slack}",
            "  push_fixture:\n",
            "    handle: '@teams-office'\n",
            "    tenant_id: '{tenant}'\n",
            "    app_id: '{app_id}'\n",
            "    app_secret: '${{PUSH_SECRET}}'\n",
            "    admin_group_ids:\n",
            "      - '{group_a}'\n",
            "      - '{group_b}'\n"
        ),
        v = COMPANY_SCHEMA_VERSION,
        slack = slack,
        tenant = TENANT_GUID,
        app_id = app_id,
        group_a = GROUP_A,
        group_b = GROUP_B,
    )
}

#[test]
fn pre_change_global_and_slack_company_load_without_rewrite() -> TestResult {
    let global_yaml = format!(
        concat!(
            "schema_version: {v}\n",
            "runner:\n",
            "  runtime: t3\n",
            "nats:\n",
            "  local: {{url: 'nats://127.0.0.1:4222', owned: true}}\n",
            "  seed: '${{NATS_SEED}}'\n"
        ),
        v = GLOBAL_SCHEMA_VERSION,
    );
    let (_dir, home) = setup_home(INGRESS_ID, &global_yaml)?;
    let slack_company = format!(
        concat!(
            "schema_version: {v}\n",
            "company: acme\n",
            "connectors:\n",
            "  slack:\n",
            "    handle: '@office'\n",
            "    app_token: '${{SLACK_APP}}'\n",
            "    bot_token: '${{SLACK_BOT}}'\n"
        ),
        v = COMPANY_SCHEMA_VERSION,
    );
    commit_company(&home, "acme", &slack_company)?;
    let acme = ProjectSlug::parse("acme")?;
    set_secret_in(
        &home,
        &SecretSource::Company(acme.clone()),
        "SLACK_APP",
        "xapp-1",
    )?;
    set_secret_in(
        &home,
        &SecretSource::Company(acme.clone()),
        "SLACK_BOT",
        "xoxb-1",
    )?;

    assert_eq!(validate(&home, &Layer::Global)?, []);
    let cfg = Configuration::load_global(&home)?;
    assert!(cfg.conversation_routes()?.is_empty());
    let candidate = Admitted::load(&home)?;
    assert!(candidate.complete);
    assert!(candidate.generation.conversation_routes().is_empty());
    let company = candidate
        .generation
        .company(&acme)
        .ok_or("missing admitted company")?;
    assert_eq!(company.connectors.len(), 1);
    assert_eq!(company.connectors[0].kind, "slack");
    Ok(())
}

#[test]
fn identifier_format_rules_enforce_guid_scope_and_https_origin_on_patch() -> TestResult {
    let global_yaml = format!(
        concat!("schema_version: {v}\n", "runner:\n", "  runtime: t3\n"),
        v = GLOBAL_SCHEMA_VERSION,
    );
    let (_dir, home) = setup_home(INGRESS_ID, &global_yaml)?;
    let acme = ProjectSlug::parse("acme")?;
    commit_company(
        &home,
        "acme",
        &format!("schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\n"),
    )?;
    set_secret_in(
        &home,
        &SecretSource::Company(acme.clone()),
        "PUSH_SECRET",
        "sec-1",
    )?;

    let layer = Layer::company(acme.clone());
    let rev = revision(&home, &layer)?;

    // Reject non-GUID tenant_id, non-slash admin_role_scope, non-HTTPS origin, and duplicate set.
    let bad_patch: Value = serde_yaml_ng::from_str(&format!(
        concat!(
            "connectors:\n",
            "  support:\n",
            "    kind: push_fixture\n",
            "    handle: '@support'\n",
            "    tenant_id: 'not-a-guid'\n",
            "    app_id: '{app}'\n",
            "    app_secret: '${{PUSH_SECRET}}'\n",
            "    admin_group_ids: ['{group_a}', '{group_a}']\n",
            "    admin_role_scope: 'no-leading-slash'\n",
            "    sharepoint_origin: 'http://contoso.sharepoint.com'\n",
        ),
        app = APP_GUID,
        group_a = GROUP_A,
    ))?;
    assert!(matches!(
        patch(&home, &layer, &rev, &bad_patch),
        Err(ConfigError::Invalid(_))
    ));

    // Accept valid formatted values even before global `nats` is configured.
    let good_patch: Value = serde_yaml_ng::from_str(&format!(
        concat!(
            "connectors:\n",
            "  support:\n",
            "    kind: push_fixture\n",
            "    handle: '@support'\n",
            "    tenant_id: '{tenant}'\n",
            "    app_id: '{app}'\n",
            "    app_secret: '${{PUSH_SECRET}}'\n",
            "    admin_group_ids: ['{group_a}', '{group_b}']\n",
            "    admin_role_scope: '/'\n",
            "    sharepoint_origin: 'https://contoso.sharepoint.com'\n",
        ),
        tenant = TENANT_GUID,
        app = APP_GUID,
        group_a = GROUP_A,
        group_b = GROUP_B,
    ))?;
    patch(&home, &layer, &rev, &good_patch)?;
    let cfg = Configuration::load_company(&home, &acme)?;
    let connectors = cfg.connectors()?;
    assert_eq!(connectors.len(), 1);
    assert_eq!(connectors[0].key, "support");
    assert_eq!(connectors[0].kind, "push_fixture");
    Ok(())
}

#[test]
fn local_route_admission_withholds_conflict_while_preserving_slack() -> TestResult {
    let (_dir, home) = setup_home(INGRESS_ID, &global_with_local_route(""))?;
    let acme = ProjectSlug::parse("acme")?;
    commit_company(&home, "acme", &acme_company_yaml(APP_GUID, true))?;
    set_secret_in(
        &home,
        &SecretSource::Company(acme.clone()),
        "SLACK_APP",
        "xapp-1",
    )?;
    set_secret_in(
        &home,
        &SecretSource::Company(acme.clone()),
        "SLACK_BOT",
        "xoxb-1",
    )?;
    set_secret_in(
        &home,
        &SecretSource::Company(acme.clone()),
        "PUSH_SECRET",
        "sec-1",
    )?;

    assert_eq!(validate(&home, &Layer::Global)?, []);
    let admitted = Admitted::load(&home)?;
    assert!(admitted.complete);
    let route = admitted
        .generation
        .conversation_route("route_acme_main")
        .ok_or("missing local route")?;
    assert_eq!(route.company, acme);
    assert_eq!(route.connector.as_str(), "push_fixture");
    assert!(!route.is_remote());

    commit_company(&home, "acme", &acme_company_yaml(OTHER_APP_GUID, true))?;
    let reloaded = Admitted::load(&home)?;
    assert!(reloaded.complete);
    assert!(
        reloaded
            .generation
            .conversation_route("route_acme_main")
            .is_none()
    );
    assert!(reloaded.findings.iter().any(|f| {
        f.kind == FindingKind::ConversationRouteWithheld
            && f.key == "ingress.conversations.route_acme_main"
    }));
    let company = reloaded
        .generation
        .company(&acme)
        .ok_or("missing company after conflict")?;
    assert!(company.connectors.iter().any(|c| c.kind == "slack"));
    Ok(())
}

fn remote_global_yaml(cluster_url: &str) -> String {
    format!(
        concat!(
            "schema_version: {v}\n",
            "runner:\n",
            "  runtime: t3\n",
            "nats:\n",
            "  local: {{url: 'nats://127.0.0.1:4222', owned: true}}\n",
            "  seed: '${{NATS_SEED}}'\n",
            "  cluster: {{url: '{cluster_url}'}}\n",
            "ingress:\n",
            "  computer: '{ingress}'\n",
            "  port: 8787\n",
            "  url: 'https://ingress.example.test'\n",
            "  conversations:\n",
            "    route_remote_1:\n",
            "      kind: push_fixture\n",
            "      computer: '{dest}'\n",
            "      company: acme\n",
            "      connector: push_fixture\n",
            "      registration:\n",
            "        tenant_id: '{tenant}'\n",
            "        app_id: '{app}'\n",
            "      ingress_public_key: '{pub_a}'\n",
            "      destination_public_key: '{pub_b}'\n",
            "      ingress_private_key: '${{INGRESS_XKEY}}'\n",
            "      destination_private_key: '${{DEST_XKEY}}'\n"
        ),
        v = GLOBAL_SCHEMA_VERSION,
        cluster_url = cluster_url,
        ingress = INGRESS_ID,
        dest = DEST_ID,
        tenant = TENANT_GUID,
        app = APP_GUID,
        pub_a = XKEY_PUB_A,
        pub_b = XKEY_PUB_B,
    )
}

#[test]
fn remote_route_refuses_plaintext_cluster_url() -> TestResult {
    let (_dir, home) = setup_home(
        INGRESS_ID,
        &remote_global_yaml("nats://cluster.example.test:4222"),
    )?;
    let findings = validate(&home, &Layer::Global)?;
    assert!(
        findings
            .iter()
            .any(|f| f.key == "nats.cluster.url" && f.kind == FindingKind::InvalidValue)
    );
    Ok(())
}

#[test]
fn remote_route_ingress_resolves_only_machine_key_and_tracks_rotation() -> TestResult {
    let (_dir, home) = setup_home(
        INGRESS_ID,
        &remote_global_yaml("tls://cluster.example.test:443"),
    )?;
    set_secret_in(
        &home,
        &SecretSource::Machine,
        "INGRESS_XKEY",
        "SX-INGRESS-1",
    )?;
    assert_eq!(validate(&home, &Layer::Global)?, []);

    let gen1 = Admitted::load(&home)?.generation;
    let r1 = gen1
        .conversation_route("route_remote_1")
        .ok_or("missing remote route")?
        .clone();
    assert!(r1.is_remote());
    let p1 = r1.pairing().ok_or("missing pairing")?;
    assert!(p1.ingress_private_key.is_some());
    assert!(p1.destination_private_key.is_none());
    assert!(!format!("{r1:?}").contains("SX-INGRESS-1"));

    set_secret_in(
        &home,
        &SecretSource::Machine,
        "INGRESS_XKEY",
        "SX-INGRESS-2",
    )?;
    let gen2 = Admitted::load(&home)?.generation;
    let r2 = gen2
        .conversation_route("route_remote_1")
        .ok_or("missing rotated route")?;
    assert_ne!(&r1, r2);
    Ok(())
}

#[test]
fn remote_route_destination_resolves_only_company_key() -> TestResult {
    let (_dir, home) = setup_home(
        DEST_ID,
        &remote_global_yaml("tls://cluster.example.test:443"),
    )?;
    let acme = ProjectSlug::parse("acme")?;
    commit_company(&home, "acme", &acme_company_yaml(APP_GUID, false))?;
    set_secret_in(
        &home,
        &SecretSource::Company(acme.clone()),
        "PUSH_SECRET",
        "sec-1",
    )?;
    set_secret_in(
        &home,
        &SecretSource::Company(acme),
        "DEST_XKEY",
        "SX-DEST-1",
    )?;

    assert_eq!(validate(&home, &Layer::Global)?, []);
    let dest_gen = Admitted::load(&home)?.generation;
    let dest_route = dest_gen
        .conversation_route("route_remote_1")
        .ok_or("missing destination route")?;
    let pairing = dest_route.pairing().ok_or("missing destination pairing")?;
    assert!(pairing.ingress_private_key.is_none());
    assert!(pairing.destination_private_key.is_some());
    Ok(())
}

#[test]
fn route_validation_refuses_non_https_ingress_url() -> TestResult {
    let global_yaml = format!(
        concat!(
            "schema_version: {v}\n",
            "runner:\n",
            "  runtime: t3\n",
            "ingress:\n",
            "  computer: '{ingress}'\n",
            "  port: 8787\n",
            "  url: 'http://127.0.0.1:8787'\n",
            "  conversations:\n",
            "    route_alpha_1:\n",
            "      kind: push_fixture\n",
            "      computer: '{ingress}'\n",
            "      company: acme\n",
            "      connector: push_fixture\n",
            "      registration: {{tenant_id: '{tenant}', app_id: '{app}'}}\n",
        ),
        v = GLOBAL_SCHEMA_VERSION,
        ingress = INGRESS_ID,
        tenant = TENANT_GUID,
        app = APP_GUID,
    );
    let (_dir, home) = setup_home(INGRESS_ID, &global_yaml)?;
    let found = validate(&home, &Layer::Global)?;
    assert!(found.iter().any(|f| f.key == "ingress.url"));
    Ok(())
}

#[test]
fn route_validation_refuses_invalid_route_token() -> TestResult {
    let global_yaml = global_with_local_route(&format!(
        concat!(
            "    bad:\n",
            "      kind: push_fixture\n",
            "      computer: '{ingress}'\n",
            "      company: acme\n",
            "      connector: push_fixture\n",
            "      registration: {{tenant_id: '{tenant}', app_id: '{other_app}'}}\n",
        ),
        ingress = INGRESS_ID,
        tenant = TENANT_GUID,
        other_app = OTHER_APP_GUID,
    ));
    let (_dir, home) = setup_home(INGRESS_ID, &global_yaml)?;
    let found = validate(&home, &Layer::Global)?;
    assert!(found.iter().any(|f| f.key == "ingress.conversations.bad"));
    Ok(())
}

#[test]
fn route_validation_refuses_non_push_connector_kind() -> TestResult {
    let global_yaml = global_with_local_route(&format!(
        concat!(
            "    route_slack_1:\n",
            "      kind: slack\n",
            "      computer: '{ingress}'\n",
            "      company: acme\n",
            "      connector: slack\n",
            "      registration: {{tenant_id: '{tenant}', app_id: '{other_app}'}}\n",
        ),
        ingress = INGRESS_ID,
        tenant = TENANT_GUID,
        other_app = OTHER_APP_GUID,
    ));
    let (_dir, home) = setup_home(INGRESS_ID, &global_yaml)?;
    let found = validate(&home, &Layer::Global)?;
    assert!(
        found
            .iter()
            .any(|f| f.key == "ingress.conversations.route_slack_1.kind")
    );
    Ok(())
}

#[test]
fn route_validation_refuses_unknown_route_field() -> TestResult {
    let global_yaml = global_with_local_route(&format!(
        concat!(
            "    route_extra_1:\n",
            "      kind: push_fixture\n",
            "      computer: '{ingress}'\n",
            "      company: acme\n",
            "      connector: push_fixture\n",
            "      registration: {{tenant_id: '{tenant}', app_id: '{other_app}'}}\n",
            "      extra_field: true\n",
        ),
        ingress = INGRESS_ID,
        tenant = TENANT_GUID,
        other_app = OTHER_APP_GUID,
    ));
    let (_dir, home) = setup_home(INGRESS_ID, &global_yaml)?;
    let found = validate(&home, &Layer::Global)?;
    assert!(found.iter().any(|f| {
        f.key == "ingress.conversations.route_extra_1.extra_field"
            && f.kind == FindingKind::UnknownKey
    }));
    Ok(())
}

#[test]
fn route_validation_refuses_malformed_registration_guid() -> TestResult {
    let global_yaml = global_with_local_route(&format!(
        concat!(
            "    route_bad_guid:\n",
            "      kind: push_fixture\n",
            "      computer: '{ingress}'\n",
            "      company: acme\n",
            "      connector: push_fixture\n",
            "      registration: {{tenant_id: 'not-guid', app_id: '{other_app}'}}\n",
        ),
        ingress = INGRESS_ID,
        other_app = OTHER_APP_GUID,
    ));
    let (_dir, home) = setup_home(INGRESS_ID, &global_yaml)?;
    let found = validate(&home, &Layer::Global)?;
    assert!(found.iter().any(|f| {
        f.key == "ingress.conversations.route_bad_guid.registration.tenant_id"
            && f.kind == FindingKind::InvalidValue
    }));
    Ok(())
}

#[test]
fn route_validation_refuses_identical_remote_xkey_public_keys() -> TestResult {
    let global_yaml = global_with_local_route(&format!(
        concat!(
            "    route_same_keys:\n",
            "      kind: push_fixture\n",
            "      computer: '{dest}'\n",
            "      company: acme\n",
            "      connector: push_fixture\n",
            "      registration: {{tenant_id: '{tenant}', app_id: '{other_app}'}}\n",
            "      ingress_public_key: '{pub_c}'\n",
            "      destination_public_key: '{pub_c}'\n",
            "      ingress_private_key: '${{IN_KEY}}'\n",
            "      destination_private_key: '${{DST_KEY}}'\n",
        ),
        dest = DEST_ID,
        tenant = TENANT_GUID,
        other_app = OTHER_APP_GUID,
        pub_c = XKEY_PUB_C,
    ));
    let (_dir, home) = setup_home(INGRESS_ID, &global_yaml)?;
    let found = validate(&home, &Layer::Global)?;
    assert!(
        found
            .iter()
            .any(|f| { f.key == "ingress.conversations.route_same_keys.destination_public_key" })
    );
    Ok(())
}

fn global_with_literal_route_private_key() -> String {
    global_with_local_route(&format!(
        concat!(
            "    route_lit_key:\n",
            "      kind: push_fixture\n",
            "      computer: '{dest}'\n",
            "      company: acme\n",
            "      connector: push_fixture\n",
            "      registration: {{tenant_id: '{tenant}', app_id: '{other_app}'}}\n",
            "      ingress_public_key: '{pub_a}'\n",
            "      destination_public_key: '{pub_b}'\n",
            "      ingress_private_key: 'SX-LITERAL-SECRET'\n",
            "      destination_private_key: '${{DST_KEY}}'\n",
        ),
        dest = DEST_ID,
        tenant = TENANT_GUID,
        other_app = OTHER_APP_GUID,
        pub_a = XKEY_PUB_A,
        pub_b = XKEY_PUB_B,
    ))
}

#[test]
fn route_validation_refuses_literal_private_key() -> TestResult {
    let (_dir, home) = setup_home(INGRESS_ID, &global_with_literal_route_private_key())?;
    let found = validate(&home, &Layer::Global)?;
    assert!(
        found
            .iter()
            .any(|f| f.key == "ingress.conversations.route_lit_key.ingress_private_key")
    );
    Ok(())
}

#[test]
fn configuration_get_redacts_literal_route_private_key() -> TestResult {
    let (_dir, home) = setup_home(INGRESS_ID, &global_with_literal_route_private_key())?;
    let cfg = Configuration::load_global(&home)?;
    let shown = cfg.get(
        Some("ingress.conversations.route_lit_key.ingress_private_key"),
        &Env::default(),
    )?;
    assert_eq!(shown, Value::String("[redacted]".into()));
    Ok(())
}

#[test]
fn route_validation_refuses_missing_destination_private_key_on_remote_route() -> TestResult {
    let global_yaml = global_with_local_route(&format!(
        concat!(
            "    route_no_dst_key:\n",
            "      kind: push_fixture\n",
            "      computer: '{dest}'\n",
            "      company: acme\n",
            "      connector: push_fixture\n",
            "      registration: {{tenant_id: '{tenant}', app_id: '{other_app}'}}\n",
            "      ingress_public_key: '{pub_a}'\n",
            "      destination_public_key: '{pub_b}'\n",
            "      ingress_private_key: '${{IN_KEY}}'\n",
        ),
        dest = DEST_ID,
        tenant = TENANT_GUID,
        other_app = OTHER_APP_GUID,
        pub_a = XKEY_PUB_A,
        pub_b = XKEY_PUB_B,
    ));
    let (_dir, home) = setup_home(INGRESS_ID, &global_yaml)?;
    let found = validate(&home, &Layer::Global)?;
    assert!(found.iter().any(|f| {
        f.key == "ingress.conversations.route_no_dst_key.destination_private_key"
            && f.kind == FindingKind::Missing
    }));
    Ok(())
}

#[test]
fn route_validation_refuses_duplicate_registration_across_routes() -> TestResult {
    let dup_global = global_with_local_route(&format!(
        concat!(
            "    route_acme_dup:\n",
            "      kind: push_fixture\n",
            "      computer: '{ingress}'\n",
            "      company: beta\n",
            "      connector: push_fixture\n",
            "      registration:\n",
            "        tenant_id: '{tenant}'\n",
            "        app_id: '{app}'\n"
        ),
        ingress = INGRESS_ID,
        tenant = TENANT_GUID,
        app = APP_GUID,
    ));
    let (_d2, dup_home) = setup_home(INGRESS_ID, &dup_global)?;
    let dup_findings = validate(&dup_home, &Layer::Global)?;
    assert!(dup_findings.iter().any(|f| {
        f.key == "ingress.conversations.route_acme_dup" && f.kind == FindingKind::InvalidValue
    }));
    Ok(())
}

#[test]
fn company_validation_refuses_unapproved_sharepoint_origin_suffix() -> TestResult {
    let global_yaml = format!(
        concat!("schema_version: {v}\n", "runner:\n", "  runtime: t3\n"),
        v = GLOBAL_SCHEMA_VERSION,
    );
    let (_dir, home) = setup_home(INGRESS_ID, &global_yaml)?;
    let acme = ProjectSlug::parse("acme")?;
    commit_company(
        &home,
        "acme",
        &format!(
            concat!(
                "schema_version: {v}\n",
                "company: acme\n",
                "connectors:\n",
                "  push_fixture:\n",
                "    handle: '@office'\n",
                "    tenant_id: '{tenant}'\n",
                "    app_id: '{app}'\n",
                "    app_secret: '${{APP_SECRET}}'\n",
                "    sharepoint_origin: 'https://evil.example.com'\n",
            ),
            v = COMPANY_SCHEMA_VERSION,
            tenant = TENANT_GUID,
            app = APP_GUID,
        ),
    )?;
    let company_findings = validate(&home, &Layer::company(acme))?;
    assert!(company_findings.iter().any(|f| {
        f.key == "connectors.push_fixture.sharepoint_origin" && f.kind == FindingKind::InvalidValue
    }));
    Ok(())
}

#[test]
fn company_layer_rejects_ingress_conversations() -> TestResult {
    let global_yaml = format!(
        concat!("schema_version: {v}\n", "runner:\n", "  runtime: t3\n"),
        v = GLOBAL_SCHEMA_VERSION,
    );
    let (_dir, home) = setup_home(INGRESS_ID, &global_yaml)?;
    let acme = ProjectSlug::parse("acme")?;
    commit_company(
        &home,
        "acme",
        &format!(
            concat!(
                "schema_version: {v}\n",
                "company: acme\n",
                "ingress:\n",
                "  conversations: {{}}\n"
            ),
            v = COMPANY_SCHEMA_VERSION,
        ),
    )?;
    let company_findings = validate(&home, &Layer::company(acme))?;
    assert!(company_findings.iter().any(|f| {
        f.key == "ingress.conversations" && f.kind == FindingKind::NotPermittedInLayer
    }));
    Ok(())
}

#[test]
fn sharepoint_origin_json_schema_pattern_matches_validator() -> TestResult {
    let format = IdentifierFormat::HttpsOrigin {
        allowed_host_suffixes: &["sharepoint.com", "sharepoint.us", "sharepoint-mil.us"],
    };
    let pattern = format.json_schema_pattern();
    let regex = regress::Regex::with_flags(&pattern, "u")
        .map_err(|err| format!("invalid ECMA-262 pattern {pattern}: {err}"))?;
    let cases = [
        ("https://contoso.sharepoint.com", true),
        ("https://contoso.sharepoint.com/", true),
        ("https://sharepoint.com", true),
        ("https://a.b.sharepoint-mil.us", true),
        ("https://Contoso.SharePoint.com", false),
        ("HTTPS://contoso.sharepoint.com", false),
        ("https://contoso.sharepoint.com:443", false),
        ("https://contoso.sharepoint.com:8443", false),
        ("https://contoso.sharepoint.com:", false),
        ("https://@contoso.sharepoint.com", false),
        ("https://user@contoso.sharepoint.com", false),
        ("https://contoso.sharepoint.com/sites/eng", false),
        ("https://contoso.sharepoint.com?k=v", false),
        ("https://contoso.sharepoint.com#frag", false),
        (" https://contoso.sharepoint.com ", false),
        ("http://contoso.sharepoint.com", false),
        ("https://evil.example.com", false),
        ("https://evilsharepoint.com", false),
        ("https://127.0.0.1", false),
    ];
    for (input, expected) in cases {
        assert_eq!(
            format.is_valid(input),
            expected,
            "validator mismatch for {input:?}"
        );
        assert_eq!(
            regex.find(input).is_some(),
            expected,
            "schema pattern {pattern} mismatch for {input:?}"
        );
    }
    Ok(())
}

#[test]
fn secret_verified_push_kind_refuses_remote_route_and_accepts_local_route() -> TestResult {
    let remote_global = format!(
        concat!(
            "schema_version: {v}\n",
            "runner:\n",
            "  runtime: t3\n",
            "nats:\n",
            "  local: {{url: 'nats://127.0.0.1:4222', owned: true}}\n",
            "  cluster: {{url: 'nats://10.0.0.1:4222'}}\n",
            "  seed: '${{NATS_SEED}}'\n",
            "ingress:\n",
            "  computer: '{ingress}'\n",
            "  port: 8787\n",
            "  url: 'https://ingress.example.test'\n",
            "  conversations:\n",
            "    route_wa_remote:\n",
            "      kind: secret_push_fixture\n",
            "      computer: '{dest}'\n",
            "      company: acme\n",
            "      connector: whatsapp\n",
            "      registration:\n",
            "        phone_number_id: '15550001111'\n",
            "      pairing:\n",
            "        ingress_public_key: '{x_a}'\n",
            "        destination_public_key: '{x_b}'\n",
            "        ingress_private_key: '${{IN_PRIV}}'\n",
            "        destination_private_key: '${{DST_PRIV}}'\n",
        ),
        v = GLOBAL_SCHEMA_VERSION,
        ingress = INGRESS_ID,
        dest = DEST_ID,
        x_a = XKEY_PUB_A,
        x_b = XKEY_PUB_B,
    );
    let (_dir, home) = setup_home(INGRESS_ID, &remote_global)?;
    let findings = validate(&home, &Layer::Global)?;
    assert!(
        findings.iter().any(|f| {
            f.key == "ingress.conversations.route_wa_remote.computer"
                && f.kind == FindingKind::InvalidValue
        }),
        "expected remote route refusal for secret-verified push kind, got: {findings:?}"
    );

    let local_global = format!(
        concat!(
            "schema_version: {v}\n",
            "runner:\n",
            "  runtime: t3\n",
            "nats:\n",
            "  local: {{url: 'nats://127.0.0.1:4222', owned: true}}\n",
            "  seed: '${{NATS_SEED}}'\n",
            "ingress:\n",
            "  computer: '{ingress}'\n",
            "  port: 8787\n",
            "  url: 'https://ingress.example.test'\n",
            "  conversations:\n",
            "    route_wa_local:\n",
            "      kind: secret_push_fixture\n",
            "      computer: '{ingress}'\n",
            "      company: acme\n",
            "      connector: whatsapp\n",
            "      registration:\n",
            "        phone_number_id: '15550001111'\n",
        ),
        v = GLOBAL_SCHEMA_VERSION,
        ingress = INGRESS_ID,
    );
    let (_dir2, home2) = setup_home(INGRESS_ID, &local_global)?;
    set_secret_in(&home2, &SecretSource::Machine, "NATS_SEED", "SUAAAA")?;
    commit_company(
        &home2,
        "acme",
        &format!(
            concat!(
                "schema_version: {v}\n",
                "company: acme\n",
                "connectors:\n",
                "  whatsapp:\n",
                "    kind: secret_push_fixture\n",
                "    handle: '@acme-wa'\n",
                "    phone_number_id: '15550001111'\n",
                "    access_token: '${{WA_TOKEN}}'\n",
                "    app_secret: '${{WA_SECRET}}'\n",
                "    verify_token: '${{WA_VERIFY}}'\n",
            ),
            v = COMPANY_SCHEMA_VERSION,
        ),
    )?;
    let acme = ProjectSlug::parse("acme")?;
    set_secret_in(
        &home2,
        &SecretSource::Company(acme.clone()),
        "WA_TOKEN",
        "tok",
    )?;
    set_secret_in(
        &home2,
        &SecretSource::Company(acme.clone()),
        "WA_SECRET",
        "sec",
    )?;
    set_secret_in(&home2, &SecretSource::Company(acme), "WA_VERIFY", "ver")?;
    let findings2 = validate(&home2, &Layer::Global)?;
    assert!(
        !findings2
            .iter()
            .any(|f| f.key.starts_with("ingress.conversations.route_wa_local")),
        "guest-local route for secret-verified push kind should validate cleanly, got: {findings2:?}"
    );
    Ok(())
}

#[test]
fn ascii_digits_and_major_minor_version_formats_reject_invalid_values_and_match_schema()
-> TestResult {
    let digits = IdentifierFormat::AsciiDigits { min: 1, max: 32 };
    let digits_re = regress::Regex::with_flags(&digits.json_schema_pattern(), "u")
        .map_err(|err| format!("invalid digits pattern: {err}"))?;
    for (input, expected) in [
        ("1", true),
        ("15550001111", true),
        ("12345678901234567890123456789012", true),
        ("", false),
        ("not-a-number-123", false),
        (" 15550001111", false),
        ("15550001111 ", false),
        ("123456789012345678901234567890123", false),
        ("1555/../evil", false),
    ] {
        assert_eq!(
            digits.is_valid(input),
            expected,
            "digits validator mismatch for {input:?}"
        );
        assert_eq!(
            digits_re.find(input).is_some(),
            expected,
            "digits schema pattern mismatch for {input:?}"
        );
    }

    let ver = IdentifierFormat::MajorMinorVersion;
    let ver_re = regress::Regex::with_flags(&ver.json_schema_pattern(), "u")
        .map_err(|err| format!("invalid version pattern: {err}"))?;
    for (input, expected) in [
        ("v22.0", true),
        ("v1.0", true),
        ("v123.456", true),
        ("22.0", false),
        ("v22", false),
        ("v22.0.1", false),
        ("v22.0/../evil", false),
        ("V22.0", false),
        (" v22.0", false),
        ("v1234.0", false),
    ] {
        assert_eq!(
            ver.is_valid(input),
            expected,
            "version validator mismatch for {input:?}"
        );
        assert_eq!(
            ver_re.find(input).is_some(),
            expected,
            "version schema pattern mismatch for {input:?}"
        );
    }

    // Company and route validation both reject malformed phone_number_id and api_version.
    let global_bad_route = format!(
        concat!(
            "schema_version: {v}\n",
            "runner:\n",
            "  runtime: t3\n",
            "nats:\n",
            "  local: {{url: 'nats://127.0.0.1:4222', owned: true}}\n",
            "  seed: '${{NATS_SEED}}'\n",
            "ingress:\n",
            "  computer: '{ingress}'\n",
            "  port: 8787\n",
            "  url: 'https://ingress.example.test'\n",
            "  conversations:\n",
            "    route_wa_bad:\n",
            "      kind: secret_push_fixture\n",
            "      computer: '{ingress}'\n",
            "      company: acme\n",
            "      connector: whatsapp\n",
            "      registration:\n",
            "        phone_number_id: 'not-a-number-123'\n",
        ),
        v = GLOBAL_SCHEMA_VERSION,
        ingress = INGRESS_ID,
    );
    let (_dir, home) = setup_home(INGRESS_ID, &global_bad_route)?;
    set_secret_in(&home, &SecretSource::Machine, "NATS_SEED", "SUAAAA")?;
    let global_findings = validate(&home, &Layer::Global)?;
    assert!(
        global_findings.iter().any(|f| {
            f.key == "ingress.conversations.route_wa_bad.registration.phone_number_id"
                && f.kind == FindingKind::InvalidValue
        }),
        "route registration must reject non-digit phone_number_id, got: {global_findings:?}"
    );

    let acme = ProjectSlug::parse("acme")?;
    commit_company(
        &home,
        "acme",
        &format!(
            concat!(
                "schema_version: {v}\n",
                "company: acme\n",
                "connectors:\n",
                "  whatsapp:\n",
                "    kind: secret_push_fixture\n",
                "    handle: '@acme-wa'\n",
                "    phone_number_id: 'not-a-number-123'\n",
                "    api_version: 'v22.0/../evil'\n",
                "    access_token: '${{WA_TOKEN}}'\n",
                "    app_secret: '${{WA_SECRET}}'\n",
                "    verify_token: '${{WA_VERIFY}}'\n",
            ),
            v = COMPANY_SCHEMA_VERSION,
        ),
    )?;
    let company_findings = validate(&home, &Layer::company(acme))?;
    assert!(
        company_findings.iter().any(|f| {
            f.key == "connectors.whatsapp.phone_number_id" && f.kind == FindingKind::InvalidValue
        }),
        "company validation must reject non-digit phone_number_id, got: {company_findings:?}"
    );
    assert!(
        company_findings.iter().any(|f| {
            f.key == "connectors.whatsapp.api_version" && f.kind == FindingKind::InvalidValue
        }),
        "company validation must reject path-traversal api_version, got: {company_findings:?}"
    );
    Ok(())
}
