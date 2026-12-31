//! Native and GitHub intake through the actual receiver and the cluster NATS endpoint.
#![allow(clippy::unwrap_used, reason = "test setup and assertions")]

use crate::common;
use crate::fixtures::documented;
use crate::fixtures::event_transport as support;
use crate::fixtures::webhooks as hooks;
use common::nats::NatsServer;
use hooks::{BODY, GITHUB, NATIVE, OLD, Receiver, SECRET, declare, events};
use instrukt_core::config::PROJECT_SCHEMA_VERSION;
use instrukt_core::ids::ProjectSlug;
use instrukt_runner::events::{EventHome, EventHomeOwner, EventRef, ReferenceKind};
use support::Computer;

fn setup() -> (Computer, NatsServer, Receiver) {
    let computer = Computer::new();
    let nats = NatsServer::new();
    declare(
        &computer,
        "{erp: {secret: '${HOOK_KEY}'}, github: {verify: github, secret: '${HOOK_KEY}'}}",
    );
    let receiver = Receiver::start(&computer, &nats);
    (computer, nats, receiver)
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF5
#[test]
fn neither_protocol_echoes_a_handshake() {
    let (_computer, nats, receiver) = setup();
    for route in [NATIVE, GITHUB] {
        assert_eq!(receiver.request("GET", route, b"", &[]).0, 405);
    }
    assert!(events(&nats).is_empty());
}

fn rejects_native(bytes: &[u8]) {
    let (_computer, nats, receiver) = setup();
    assert_eq!(receiver.signed(NATIVE, bytes, SECRET, &[]).0, 400);
    assert!(events(&nats).is_empty());
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF8
#[test]
fn verified_malformed_json_is_a_client_error() {
    rejects_native(b"{");
}

/// A company home `name` holding `document` after its `company` line, its
/// `ACME_HOOK` reference recorded in its own secrets file.
fn company_home(computer: &Computer, name: &str, document: &str) {
    let dir = computer.env.instrukt_home().join("companies").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("company.yaml"),
        format!(
            "schema_version: {}\n{document}",
            instrukt_core::config::COMPANY_SCHEMA_VERSION
        ),
    )
    .unwrap();
    computer
        .env
        .instrukt(&computer.env.path(""))
        .args(["secrets", "set", "ACME_HOOK", "--company", name])
        .write_stdin(SECRET)
        .assert()
        .success();
}

/// A company folder holding exactly `document`, which `instrukt` refuses
/// to treat as a company, with a signing value for `ACME_HOOK` beside it.
fn invalid_company_home(computer: &Computer, name: &str, document: &str) {
    use std::os::unix::fs::PermissionsExt;
    let dir = computer.env.instrukt_home().join("companies").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("company.yaml"), document).unwrap();
    std::fs::write(dir.join("secrets.env"), format!("ACME_HOOK={SECRET}\n")).unwrap();
    std::fs::set_permissions(
        dir.join("secrets.env"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF16
#[test]
fn a_company_source_relays_its_event_with_the_company_origin_and_subject() {
    let (computer, nats, receiver) = setup();
    company_home(
        &computer,
        "acme",
        "company: acme\nwebhooks: {erp: {secret: '${ACME_HOOK}'}}\n",
    );
    assert_eq!(
        receiver
            .signed("/hooks/inbound/company/acme/erp", BODY, SECRET, &[])
            .0,
        202
    );
    let relayed = events(&nats);
    assert_eq!(relayed.len(), 1);
    let event = &relayed[0];
    // The declared home and domain are the identity the event carries.
    let origin = EventHome::Company(ProjectSlug::parse("acme").unwrap());
    let source = EventRef::new(
        ReferenceKind::InboundSource,
        &format!("erp:{}", String::from(origin.clone())),
    )
    .unwrap();
    assert_eq!(event.home, origin);
    assert_eq!(event.home_owner, EventHomeOwner::None);
    assert_eq!(event.subject, source);
    assert_eq!(event.source, computer.computer());
    assert_eq!(
        serde_json::Value::Object(event.data.clone()),
        serde_json::json!({"invoice": 42})
    );
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF17
#[test]
fn registration_and_the_source_are_both_required_for_a_route() {
    let (computer, nats, receiver) = setup();
    assert_eq!(
        receiver
            .signed("/hooks/inbound/project/absent/erp", BODY, SECRET, &[])
            .0,
        404
    );
    // No home for the named company, a folder whose settings name another
    // company, and a company home that declares no such source.
    invalid_company_home(
        &computer,
        "misnamed",
        &format!(
            "schema_version: {}\ncompany: acme\nwebhooks: {{erp: {{secret: '${{ACME_HOOK}}'}}}}\n",
            instrukt_core::config::COMPANY_SCHEMA_VERSION
        ),
    );
    company_home(
        &computer,
        "acme",
        "company: acme\nwebhooks: {erp: {secret: '${ACME_HOOK}'}}\n",
    );
    // Folders whose settings document is invalid: a non-name identity, and
    // no schema version.
    invalid_company_home(
        &computer,
        "numbered",
        &format!(
            "schema_version: {}\ncompany: 17\nwebhooks: {{erp: {{secret: '${{ACME_HOOK}}'}}}}\n",
            instrukt_core::config::COMPANY_SCHEMA_VERSION
        ),
    );
    invalid_company_home(
        &computer,
        "unversioned",
        "company: unversioned\nwebhooks: {erp: {secret: '${ACME_HOOK}'}}\n",
    );
    for route in [
        "/hooks/inbound/company/absent/erp",
        "/hooks/inbound/company/misnamed/erp",
        "/hooks/inbound/company/numbered/erp",
        "/hooks/inbound/company/unversioned/erp",
        "/hooks/inbound/company/acme/billing",
    ] {
        assert_eq!(receiver.signed(route, BODY, SECRET, &[]).0, 404, "{route}");
    }
    declare(&computer, "{}");
    assert_eq!(receiver.signed(NATIVE, BODY, SECRET, &[]).0, 404);
    assert_eq!(
        receiver
            .signed(
                "/hooks/inbound/project/fork/erp?secret=value",
                BODY,
                SECRET,
                &[]
            )
            .0,
        404
    );
    assert!(events(&nats).is_empty());
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF18
#[test]
fn authentication_precedes_even_malformed_body_parsing() {
    let (_computer, nats, receiver) = setup();
    assert_eq!(receiver.request("POST", NATIVE, b"{", &[]).0, 401);
    let signature = hooks::signature(BODY, SECRET);
    assert_eq!(
        receiver
            .request("POST", NATIVE, b"{", &[("X-Hook-Signature", &signature)])
            .0,
        401
    );
    assert!(events(&nats).is_empty());
}

fn invalid_declaration(declaration: &str, snapshot: &str) {
    let env = common::TestEnv::new();
    let project = env.git_repo("fork");
    project.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: fork\nmodules: {{todos: false}}\nwebhooks: {declaration}\n"
        ),
    );
    let result = env.run(project.path(), ["config", "validate"]).failure();
    let stdout = String::from_utf8_lossy(&result.get_output().stdout)
        .replace(project.path().to_str().unwrap(), "[PROJECT]");
    assert!(result.get_output().stderr.is_empty());
    insta::assert_snapshot!(snapshot, stdout);
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF19
#[test]
fn literal_signing_material_is_refused_without_echoing_it() {
    invalid_declaration(
        "{erp: {secret: literal-signing-material}}",
        "literal-secret",
    );
}

#[test]
fn unknown_declaration_fields_do_not_disclose_the_rejected_input() {
    invalid_declaration(
        "{erp: {literal-signing-material: person, secret: '${HOOK_KEY}'}}",
        "malformed-declaration",
    );
}

#[test]
fn unknown_verification_schemes_are_named_findings() {
    invalid_declaration(
        "{billing: {verify: stripe, secret: '${HOOK_KEY}', name_from: type}}",
        "unknown-verification",
    );
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF20
#[test]
fn declarations_are_added_changed_and_removed_without_a_restart() {
    let (computer, nats, receiver) = setup();
    declare(&computer, "{}");
    assert_eq!(receiver.signed(NATIVE, BODY, SECRET, &[]).0, 404);
    declare(&computer, "{erp: {secret: '${HOOK_KEY}'}}");
    assert_eq!(receiver.signed(NATIVE, BODY, SECRET, &[]).0, 202);
    declare(&computer, "{erp: {secret: '${OLD_KEY}'}}");
    assert_eq!(receiver.signed(NATIVE, BODY, SECRET, &[]).0, 401);
    assert_eq!(receiver.signed(NATIVE, BODY, OLD, &[]).0, 202);
    declare(&computer, "{}");
    assert_eq!(receiver.signed(NATIVE, BODY, OLD, &[]).0, 404);
    assert_eq!(events(&nats).len(), 1);
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF21
#[test]
fn unknown_external_vocabulary_carries_opaque_payload_unchanged() {
    let (computer, nats, receiver) = setup();
    declare(&computer, "{exotic: {secret: '${HOOK_KEY}'}}");
    let wrapper = serde_json::json!({ "name":"fact.observed", "payload":{"instructions":["opaque"],"null":null,"n":[1,2]}});
    assert_eq!(
        receiver
            .signed(
                "/hooks/inbound/project/fork/exotic",
                &serde_json::to_vec(&wrapper).unwrap(),
                SECRET,
                &[]
            )
            .0,
        202
    );
    assert_eq!(
        events(&nats)[0].data,
        wrapper["payload"].as_object().unwrap().clone()
    );
    computer.subscribe("exotic.fact.observed");
    computer.tick();
    assert_eq!(computer.accepted(), 1);
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF22
#[test]
fn native_names_cannot_contain_empty_segments() {
    rejects_native(br#"{"name":"invoice..paid","payload":{}}"#);
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF23
#[test]
fn disconnected_cluster_is_a_transient_failure_not_local_acceptance() {
    let (computer, mut nats, receiver) = setup();
    nats.stop();
    assert_eq!(receiver.signed(NATIVE, BODY, SECRET, &[]).0, 502);
    assert_eq!(computer.accepted(), 0);
    nats.restart();
    assert_eq!(receiver.signed(NATIVE, BODY, SECRET, &[]).0, 202);
    assert_eq!(events(&nats).len(), 1);
}

#[test]
fn unreadable_declaring_homes_are_not_absent_endpoints() {
    let (computer, nats, receiver) = setup();
    std::fs::remove_file(computer.project.path().join("instrukt.yaml")).unwrap();
    assert_eq!(receiver.signed(NATIVE, BODY, SECRET, &[]).0, 500);
    // An existing company home that cannot be inspected is a failure, never
    // an absent endpoint.
    company_home(
        &computer,
        "acme",
        "company: acme\nwebhooks: {erp: {secret: '${ACME_HOOK}'}}\n",
    );
    let home = computer.env.instrukt_home().join("companies/acme");
    std::fs::set_permissions(
        &home,
        <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o000),
    )
    .unwrap();
    let status = receiver
        .signed("/hooks/inbound/company/acme/erp", BODY, SECRET, &[])
        .0;
    std::fs::set_permissions(
        &home,
        <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
    )
    .unwrap();
    assert_eq!(status, 500);
    assert!(events(&nats).is_empty());
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF24
#[test]
fn unresolved_previous_secret_blocks_the_whole_declaration_safely() {
    let (computer, nats, receiver) = setup();
    declare(
        &computer,
        "{erp: {secret: '${HOOK_KEY}', previous_secret: '${MISSING}'}}",
    );
    let (status, diagnostic) = receiver.signed(NATIVE, BODY, SECRET, &[]);
    assert_eq!(status, 500);
    insta::assert_snapshot!(diagnostic, @"project fork: `${MISSING}` machine-local secrets.env: missing or blank required value");
    assert!(events(&nats).is_empty());
}

#[test]
fn unresolved_signing_reference_has_a_redacted_config_validation_diagnostic() {
    let computer = Computer::new();
    computer.tick();
    std::fs::write(
        computer.env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\ningress: {{computer: '{}', port: 8765}}\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION,
            computer.computer()
        ),
    )
    .unwrap();
    declare(
        &computer,
        "{erp: {secret: '${HOOK_KEY}', previous_secret: '${MISSING}'}}",
    );
    let result = computer
        .env
        .run(computer.project.path(), ["config", "validate"])
        .failure();
    insta::assert_snapshot!(
        "missing-secret",
        String::from_utf8_lossy(&result.get_output().stdout)
            .replace(computer.project.path().to_str().unwrap(), "[PROJECT]")
    );
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF25
#[test]
fn github_json_and_parameterized_form_have_identical_meaning() {
    let (_computer, nats, receiver) = setup();
    let json = br#"{"repository":{"full_name":"owner/repo"},"ref":"refs/heads/main"}"#;
    let form = form_urlencoded::Serializer::new(String::new())
        .append_pair("payload", std::str::from_utf8(json).unwrap())
        .finish();
    assert_eq!(
        receiver
            .signed(
                GITHUB,
                json,
                SECRET,
                &[
                    ("Content-Type", "application/json"),
                    ("X-GitHub-Event", "push")
                ]
            )
            .0,
        202
    );
    assert_eq!(
        receiver
            .signed(
                GITHUB,
                form.as_bytes(),
                SECRET,
                &[
                    (
                        "Content-Type",
                        "application/x-www-form-urlencoded; charset=utf-8"
                    ),
                    ("X-GitHub-Event", "push")
                ]
            )
            .0,
        202
    );
    let events = events(&nats);
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].data, events[1].data);
    assert_eq!(events[0].event_type, events[1].event_type);
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF26
#[test]
fn duplicate_github_form_fields_are_refused() {
    let (_computer, nats, receiver) = setup();
    assert_eq!(
        receiver
            .signed(
                GITHUB,
                b"payload=%7B%7D&payload=%7B%7D",
                SECRET,
                &[("Content-Type", "application/x-www-form-urlencoded")]
            )
            .0,
        400
    );
    assert!(events(&nats).is_empty());
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF27
#[test]
fn current_and_previous_verify_until_previous_is_removed() {
    let (computer, nats, receiver) = setup();
    declare(
        &computer,
        "{erp: {secret: '${HOOK_KEY}', previous_secret: '${OLD_KEY}'}}",
    );
    let new = receiver.signed(NATIVE, BODY, SECRET, &[]);
    let old = receiver.signed(NATIVE, BODY, OLD, &[]);
    assert_eq!(new.0, 202);
    assert_eq!(old, new);
    declare(&computer, "{erp: {secret: '${HOOK_KEY}'}}");
    assert_eq!(receiver.signed(NATIVE, BODY, OLD, &[]).0, 401);
    assert_eq!(events(&nats).len(), 1);
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF28
#[test]
fn signing_references_are_machine_local_and_config_reads_preserve_references() {
    let mut computer = Computer::without_upstream(&[]);
    let nats = NatsServer::new();
    computer.env.set_env("HOOK_KEY", "process-override");
    declare(
        &computer,
        "{erp: {secret: '${HOOK_KEY}'}, github: {verify: github, secret: '${HOOK_KEY}'}}",
    );
    let receiver = Receiver::start(&computer, &nats);
    let other = documented::project(&computer.env, "other", &[]);
    documented::sync(&computer.env, &other);
    other.write(
        "instrukt.yaml",
        &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: other\nwebhooks: {{erp: {{secret: '${{OTHER_HOOK_KEY}}'}}}}\n"),
    );
    computer
        .env
        .instrukt(other.path())
        .args(["secrets", "set", "OTHER_HOOK_KEY"])
        .write_stdin("other-project-key")
        .assert()
        .success();
    computer
        .project
        .write(".env", "HOOK_KEY=other-project-key\n");
    assert_eq!(
        receiver
            .signed("/hooks/inbound/project/other/erp", BODY, SECRET, &[])
            .0,
        401
    );
    assert_eq!(
        receiver
            .signed(
                "/hooks/inbound/project/other/erp",
                BODY,
                "other-project-key",
                &[]
            )
            .0,
        202
    );
    assert_eq!(
        receiver.signed(NATIVE, BODY, "other-project-key", &[]).0,
        401
    );
    assert_eq!(receiver.signed(NATIVE, BODY, SECRET, &[]).0, 202);
    assert_eq!(
        receiver.signed(NATIVE, BODY, "process-override", &[]).0,
        401
    );
    let result = computer
        .env
        .run(
            computer.project.path(),
            ["config", "get", "webhooks", "--json"],
        )
        .success();
    insta::assert_snapshot!(
        "source-references",
        String::from_utf8_lossy(&result.get_output().stdout)
    );
    std::fs::remove_file(computer.env.instrukt_home().join("secrets.env")).unwrap();
    let (status, diagnostic) = receiver.signed(NATIVE, BODY, "process-override", &[]);
    assert_eq!(status, 500);
    insta::assert_snapshot!("unavailable-machine-signing-reference", diagnostic);
    assert_eq!(events(&nats).len(), 2);
}

#[test]
fn non_ingress_computers_validate_references_without_project_signing_values() {
    let computer = Computer::without_upstream(&[]);
    declare(
        &computer,
        "{erp: {secret: '${HOOK_KEY}'}, github: {verify: github, secret: '${HOOK_KEY}'}}",
    );
    let global = computer.env.instrukt_home().join("instrukt.yaml");
    std::fs::write(
        &global,
        format!(
            "schema_version: {}\ningress: {{computer: 'abcdef0123456789', port: 8765}}\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    std::fs::remove_file(computer.env.instrukt_home().join("secrets.env")).unwrap();
    computer
        .env
        .run(computer.project.path(), ["config", "validate"])
        .success();
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF29
#[test]
fn payload_field_names_are_normalized_without_changing_the_payload() {
    let (computer, nats, receiver) = setup();
    declare(&computer, "{erp: {secret: '${HOOK_KEY}', name_from: type}}");
    let payload =
        serde_json::json!({"type":"Invoice.Payment-Succeeded", "domain":"ignored", "amount":42});
    assert_eq!(
        receiver
            .signed(NATIVE, &serde_json::to_vec(&payload).unwrap(), SECRET, &[])
            .0,
        202
    );
    let event = events(&nats).remove(0);
    computer.subscribe("erp.invoice.payment_succeeded");
    computer.tick();
    assert_eq!(computer.accepted(), 1);
    assert_eq!(event.data, payload.as_object().unwrap().clone());
    // Without the named field the sender's event is refused and not relayed.
    assert_eq!(receiver.signed(NATIVE, b"{}", SECRET, &[]).0, 400);
    // Nor is a name that normalizes to an invalid one.
    assert_eq!(
        receiver
            .signed(NATIVE, br#"{"type":"invoice..paid"}"#, SECRET, &[])
            .0,
        400
    );
    assert_eq!(events(&nats).len(), 1);
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF30
#[test]
fn a_fixed_name_preserves_the_whole_document() {
    let (computer, nats, receiver) = setup();
    declare(
        &computer,
        "{erp: {secret: '${HOOK_KEY}', name: issue_alert}}",
    );
    let payload = serde_json::json!({"name":"untrusted.other", "payload":{"id":42}});
    assert_eq!(
        receiver
            .signed(NATIVE, &serde_json::to_vec(&payload).unwrap(), SECRET, &[])
            .0,
        202
    );
    let received = events(&nats);
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].event_type, "erp.issue_alert");
    assert_eq!(received[0].data, payload.as_object().unwrap().clone());
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF31
#[test]
fn an_undeclared_domain_has_no_endpoint() {
    let (_computer, nats, receiver) = setup();
    assert_eq!(
        receiver
            .signed("/hooks/inbound/project/fork/undeclared", BODY, SECRET, &[])
            .0,
        404
    );
    assert!(events(&nats).is_empty());
}

fn generic_setup() -> (Computer, NatsServer, Receiver) {
    let computer = Computer::without_upstream(&[]);
    let nats = NatsServer::new();
    declare(
        &computer,
        "{sentry: {verify: hmac-sha256, header: Sentry-Hook-Signature, secret: '${HOOK_KEY}', previous_secret: '${OLD_KEY}', name: issue_alert}}",
    );
    let receiver = Receiver::start(&computer, &nats);
    (computer, nats, receiver)
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF32
#[test]
fn generic_sender_is_verified_with_the_declared_header_and_either_key() {
    let (computer, nats, receiver) = generic_setup();
    let route = "/hooks/inbound/project/fork/sentry";
    let header = "Sentry-Hook-Signature";
    let current = hooks::signature(b"{}", SECRET);
    // Correcting the ambiguous header permits this same delivery to be retried.
    let duplicate = [(header, current.as_str()), (header, current.as_str())];
    assert_eq!(receiver.request("POST", route, b"{}", &duplicate).0, 401);
    assert!(events(&nats).is_empty());
    let bare = current.strip_prefix("sha256=").unwrap();
    assert_eq!(
        receiver
            .request("POST", route, b"{}", &[("sentry-hook-signature", bare)])
            .0,
        202
    );
    let previous_body = br#"{"delivery":2}"#;
    let previous = hooks::signature(previous_body, OLD);
    assert_eq!(
        receiver
            .request("POST", route, previous_body, &[(header, &previous)])
            .0,
        202
    );
    let delivered = events(&nats);
    assert_eq!(delivered.len(), 2);
    assert_eq!(
        delivered[1].data,
        serde_json::from_slice::<serde_json::Map<String, serde_json::Value>>(previous_body)
            .unwrap()
    );
    let event = &delivered[0];
    assert_eq!(
        event.subject,
        instrukt_runner::events::EventRef::new(
            instrukt_runner::events::ReferenceKind::InboundSource,
            "sentry:project:fork"
        )
        .unwrap()
    );
    computer.subscribe("sentry.issue_alert");
    computer.tick();
    assert_eq!(computer.accepted(), 2);
}

#[test]
fn generic_hmac_accepts_a_prefixed_digest_and_suppresses_repeats() {
    let (_computer, nats, receiver) = generic_setup();
    let signature = hooks::signature(b"{}", SECRET);
    assert_eq!(
        receiver
            .request(
                "POST",
                "/hooks/inbound/project/fork/sentry",
                b"{}",
                &[("Sentry-Hook-Signature", &signature)]
            )
            .0,
        202
    );
    assert_eq!(
        receiver
            .request(
                "POST",
                "/hooks/inbound/project/fork/sentry",
                b"{}",
                &[("Sentry-Hook-Signature", &signature)]
            )
            .0,
        202
    );
    assert_eq!(events(&nats).len(), 1);
}

#[test]
fn generic_hmac_rotation_ends_previous_key_acceptance_on_the_next_request() {
    let (computer, nats, receiver) = generic_setup();
    let signature = hooks::signature(b"{}", OLD);
    assert_eq!(
        receiver
            .request(
                "POST",
                "/hooks/inbound/project/fork/sentry",
                b"{}",
                &[("Sentry-Hook-Signature", &signature)]
            )
            .0,
        202
    );
    declare(
        &computer,
        "{sentry: {verify: hmac-sha256, header: Sentry-Hook-Signature, secret: '${HOOK_KEY}', name: issue_alert}}",
    );
    assert_eq!(
        receiver
            .request(
                "POST",
                "/hooks/inbound/project/fork/sentry",
                b"{}",
                &[("Sentry-Hook-Signature", &signature)]
            )
            .0,
        401
    );
    assert_eq!(events(&nats).len(), 1);
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF33
#[test]
fn domains_select_independent_secrets_subjects_and_publication_claims() {
    let (computer, nats, receiver) = setup();
    declare(
        &computer,
        "{erp: {secret: '${HOOK_KEY}'}, billing: {secret: '${OLD_KEY}'}}",
    );
    assert_eq!(
        receiver
            .signed("/hooks/inbound/project/fork/billing", BODY, SECRET, &[])
            .0,
        401
    );
    assert_eq!(
        receiver
            .signed("/hooks/inbound/project/fork/billing", BODY, OLD, &[])
            .0,
        202
    );
    assert_eq!(receiver.signed(NATIVE, BODY, SECRET, &[]).0, 202);
    let events = events(&nats);
    assert_eq!(events.len(), 2);
    assert_ne!(events[0].event_type, events[1].event_type);
    assert_ne!(events[0].subject, events[1].subject);
    assert_ne!(events[0].id, events[1].id);
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF34
#[test]
fn declared_external_state_extracts_a_stable_payload_subject_and_keeps_other_names_occurrences() {
    let (computer, nats, receiver) = setup();
    declare(
        &computer,
        "{erp: {secret: '${HOOK_KEY}', state: [updated], subject_from: customer.id}}",
    );
    for subject in ["first", "second"] {
        let body = serde_json::json!({"name":"updated","payload":{"customer":{"id":subject}}});
        assert_eq!(
            receiver
                .signed(NATIVE, &serde_json::to_vec(&body).unwrap(), SECRET, &[])
                .0,
            202
        );
    }
    let received = events(&nats);
    assert_eq!(received.len(), 2);
    assert_ne!(received[0].subject, received[1].subject);
    let kind: instrukt_core::event_type::DeliveryKind =
        serde_json::from_value(received[0].extensions["inbound_delivery"].clone()).unwrap();
    assert_eq!(kind, instrukt_core::event_type::DeliveryKind::State);
    let missing = serde_json::json!({"name":"updated","payload":{}});
    assert_eq!(
        receiver
            .signed(NATIVE, &serde_json::to_vec(&missing).unwrap(), SECRET, &[])
            .0,
        400
    );
    assert_eq!(events(&nats).len(), 2);
    let other = serde_json::json!({"name":"created","payload":{"customer":{"id":"third"}}});
    assert_eq!(
        receiver
            .signed(NATIVE, &serde_json::to_vec(&other).unwrap(), SECRET, &[])
            .0,
        202
    );
    assert!(!events(&nats)[2].extensions.contains_key("inbound_delivery"));
}
// spec: project/instrukt/spec/feature/configuration/layered-configuration UC-CL5
#[test]
fn external_state_configuration_requires_the_payload_subject_declaration() {
    invalid_declaration(
        "{erp: {secret: '${HOOK_KEY}', state: [updated]}}",
        "state-subject-required",
    );
    let (computer, _nats, _receiver) = setup();
    declare(
        &computer,
        "{erp: {secret: '${HOOK_KEY}', state: [updated], subject_from: customer.id}}",
    );
    let shown = computer
        .env
        .run(
            computer.project.path(),
            ["config", "get", "webhooks", "--json"],
        )
        .success();
    insta::assert_snapshot!(
        "external-state-source-config",
        String::from_utf8_lossy(&shown.get_output().stdout)
    );
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF35
#[test]
fn scoped_bearer_webhook_raises_only_its_configured_event_and_isolates_credentials() {
    let computer = Computer::new();
    let nats = NatsServer::new();
    let studio_token = format!("studio-bearer-current-{}", std::process::id());
    for (name, value) in [
        ("STUDIO_TOKEN", studio_token.as_str()),
        ("STUDIO_OLD", "studio-bearer-previous-token"),
        ("OTHER_TOKEN", "other-bearer-dedicated-token"),
    ] {
        computer
            .env
            .instrukt(computer.project.path())
            .args(["secrets", "set", name])
            .write_stdin(value)
            .assert()
            .success();
    }
    declare(
        &computer,
        "{erp: {secret: '${HOOK_KEY}'}, studio: {verify: bearer, secret: '${STUDIO_TOKEN}', previous_secret: '${STUDIO_OLD}', name: document_saved}, other: {verify: bearer, secret: '${OTHER_TOKEN}', name: run_finished}}",
    );
    let receiver = Receiver::start_with_https_url(&computer, &nats);
    let studio = "/hooks/inbound/project/fork/studio";
    let other = "/hooks/inbound/project/fork/other";
    let auth = format!("Bearer {studio_token}");
    let auth = auth.as_str();
    let basic_auth = format!("Basic {studio_token}");
    let double_space_auth = format!("Bearer  {studio_token}");

    // Reject missing, wrong-scheme, malformed, duplicate, and wrong tokens before body parsing/sizing.
    assert_eq!(receiver.request("POST", studio, b"{", &[]).0, 401);
    assert_eq!(
        receiver
            .request("POST", studio, b"{", &[("Authorization", &basic_auth)])
            .0,
        401
    );
    assert_eq!(
        receiver
            .request(
                "POST",
                studio,
                b"{",
                &[("Authorization", &double_space_auth)]
            )
            .0,
        401
    );
    assert_eq!(
        receiver
            .request(
                "POST",
                studio,
                b"{}",
                &[("Authorization", auth), ("Authorization", auth)]
            )
            .0,
        401
    );
    // An oversized unauthenticated request is rejected with 401 before buffering the body,
    // while an oversized authenticated request receives 413.
    let oversized = vec![b'a'; 5 * 1024 * 1024 + 1];
    assert_eq!(
        receiver
            .request(
                "POST",
                studio,
                &oversized,
                &[("Authorization", "Bearer wrong-token")]
            )
            .0,
        401
    );
    assert_eq!(
        receiver
            .request("POST", studio, &oversized, &[("Authorization", auth)])
            .0,
        413
    );
    // Cross-scheme and cross-source credential isolation.
    assert_eq!(
        receiver
            .request("POST", NATIVE, BODY, &[("Authorization", auth)])
            .0,
        401
    );
    assert_eq!(receiver.signed(studio, b"{}", &studio_token, &[]).0, 401);
    assert_eq!(
        receiver
            .request("POST", other, b"{}", &[("Authorization", auth)])
            .0,
        401
    );

    // Valid bearer POST raises only studio.document_saved even when payload attempts to name another event.
    let payload = serde_json::json!({
        "name": "other.event",
        "domain": "erp",
        "message_id": "msg-001",
        "drive_ref": "folder/invoice.pdf"
    });
    let bytes = serde_json::to_vec(&payload).unwrap();
    assert_eq!(
        receiver
            .request(
                "POST",
                studio,
                &bytes,
                &[("Authorization", auth), ("Content-Type", "text/plain")]
            )
            .0,
        202
    );
    // Exact repeat within the duplicate window is accepted without publishing a second event.
    assert_eq!(
        receiver
            .request("POST", studio, &bytes, &[("Authorization", auth)])
            .0,
        202
    );
    // Malformed body after valid auth is a client error.
    assert_eq!(
        receiver
            .request("POST", studio, b"{", &[("Authorization", auth)])
            .0,
        400
    );

    // Rotation: previous_secret accepts during overlap, then immediately stops after removal.
    let rotated_payload = br#"{"message_id":"msg-002"}"#;
    assert_eq!(
        receiver
            .request(
                "POST",
                studio,
                rotated_payload,
                &[("Authorization", "bearer studio-bearer-previous-token")]
            )
            .0,
        202
    );
    declare(
        &computer,
        "{erp: {secret: '${HOOK_KEY}'}, studio: {verify: bearer, secret: '${STUDIO_TOKEN}', name: document_saved}, other: {verify: bearer, secret: '${OTHER_TOKEN}', name: run_finished}}",
    );
    assert_eq!(
        receiver
            .request(
                "POST",
                studio,
                br#"{"message_id":"msg-003"}"#,
                &[("Authorization", "Bearer studio-bearer-previous-token")]
            )
            .0,
        401
    );

    let relayed = events(&nats);
    assert_eq!(relayed.len(), 2);
    assert_eq!(relayed[0].event_type, "studio.document_saved");
    assert_eq!(relayed[0].data, payload.as_object().unwrap().clone());
    assert_eq!(
        relayed[0].extensions.get("inbound_verify"),
        Some(&serde_json::json!("bearer"))
    );
    assert_eq!(relayed[1].event_type, "studio.document_saved");

    computer.subscribe("studio.document_saved");
    computer.tick();
    assert_eq!(computer.accepted(), 2);

    // Config output keeps raw ${NAME} references without exposing expanded token values.
    let shown = computer
        .env
        .run(
            computer.project.path(),
            ["config", "get", "webhooks", "--json"],
        )
        .success();
    let parsed: serde_json::Value = serde_json::from_slice(&shown.get_output().stdout).unwrap();
    assert_eq!(parsed["studio"]["secret"], "${STUDIO_TOKEN}");
    assert_eq!(parsed["studio"]["verify"], "bearer");
    assert_eq!(parsed["studio"]["name"], "document_saved");
}

#[test]
fn bearer_webhook_requires_https_ingress_url_without_affecting_signed_sources() {
    let computer = Computer::new();
    let nats = NatsServer::new();
    computer
        .env
        .instrukt(computer.project.path())
        .args(["secrets", "set", "STUDIO_TOKEN"])
        .write_stdin("studio-only-token")
        .assert()
        .success();
    declare(
        &computer,
        "{erp: {secret: '${HOOK_KEY}'}, studio: {verify: bearer, secret: '${STUDIO_TOKEN}', name: document_saved}}",
    );
    // Start with a non-HTTPS loopback ingress.url (and missing HTTPS).
    let receiver = Receiver::start_with_url(&computer, &nats);
    assert_eq!(
        receiver
            .request(
                "POST",
                "/hooks/inbound/project/fork/studio",
                b"{}",
                &[("Authorization", "Bearer studio-only-token")]
            )
            .0,
        500
    );
    // Signed source in the same home continues working normally.
    assert_eq!(receiver.signed(NATIVE, BODY, SECRET, &[]).0, 202);
    assert_eq!(events(&nats).len(), 1);
    // Validation on ingress refuses missing/non-HTTPS ingress.url for bearer webhooks.
    computer
        .env
        .run(computer.project.path(), ["config", "validate"])
        .failure();

    // An invalid ingress.url edit under a running receiver fails closed for bearer
    // without breaking signed deliveries or unsigned 401 rejections.
    let global = computer.env.instrukt_home().join("instrukt.yaml");
    let invalid_global = std::fs::read_to_string(&global).unwrap().replace(
        &format!("http://127.0.0.1:{}", receiver.port()),
        "https://hooks.example.test?bad=1",
    );
    std::fs::write(&global, invalid_global).unwrap();
    assert_eq!(
        receiver
            .request(
                "POST",
                "/hooks/inbound/project/fork/studio",
                b"{}",
                &[("Authorization", "Bearer studio-only-token")]
            )
            .0,
        500
    );
    assert_eq!(receiver.request("POST", NATIVE, BODY, &[]).0, 401);
    let second_body = br#"{"name":"paid","payload":{"invoice":2}}"#;
    assert_eq!(receiver.signed(NATIVE, second_body, SECRET, &[]).0, 202);
    assert_eq!(events(&nats).len(), 2);
}

#[test]
fn bearer_webhook_refuses_shared_token_values_across_references_and_homes() {
    let computer = Computer::without_upstream(&[]);
    let nats = NatsServer::new();
    for (name, value) in [
        ("STUDIO_TOKEN", "shared-secret-value"),
        ("SIBLING_TOKEN", "shared-secret-value"),
    ] {
        computer
            .env
            .instrukt(computer.project.path())
            .args(["secrets", "set", name])
            .write_stdin(value)
            .assert()
            .success();
    }
    declare(
        &computer,
        "{erp: {secret: '${HOOK_KEY}'}, studio: {verify: bearer, secret: '${STUDIO_TOKEN}', name: document_saved}}",
    );
    let receiver = Receiver::start_with_https_url(&computer, &nats);

    // Another registered project using a different ${NAME} holding the same token value.
    let other = documented::project(&computer.env, "other", &[]);
    documented::sync(&computer.env, &other);
    other.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: other\nwebhooks: {{billing: {{verify: bearer, secret: '${{SIBLING_TOKEN}}', name: paid}}}}\n"
        ),
    );
    let (status, diagnostic) = receiver.request(
        "POST",
        "/hooks/inbound/project/fork/studio",
        b"{}",
        &[("Authorization", "Bearer shared-secret-value")],
    );
    assert_eq!(status, 500);
    insta::assert_snapshot!(
        diagnostic,
        @"project fork: bearer token is shared with another webhook source; configure a dedicated secret"
    );
    assert!(events(&nats).is_empty());
    computer
        .env
        .run(computer.project.path(), ["config", "validate"])
        .failure();

    // Unauthenticated requests still get 401 without revealing the conflict.
    assert_eq!(
        receiver
            .request(
                "POST",
                "/hooks/inbound/project/fork/studio",
                b"{}",
                &[("Authorization", "Bearer wrong-token")]
            )
            .0,
        401
    );
}

#[test]
fn company_bearer_webhook_isolates_company_origin_and_secrets() {
    let computer = Computer::new();
    let nats = NatsServer::new();
    declare(&computer, "{erp: {secret: '${HOOK_KEY}'}}");
    let receiver = Receiver::start_with_https_url(&computer, &nats);

    let dir = computer.env.instrukt_home().join("companies").join("acme");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("company.yaml"),
        format!(
            "schema_version: {}\ncompany: acme\nwebhooks: {{studio: {{verify: bearer, secret: '${{ACME_STUDIO}}', name: invoice_saved}}}}\n",
            instrukt_core::config::COMPANY_SCHEMA_VERSION
        ),
    )
    .unwrap();
    computer
        .env
        .instrukt(&computer.env.path(""))
        .args(["secrets", "set", "ACME_STUDIO", "--company", "acme"])
        .write_stdin("acme-dedicated-bearer-token")
        .assert()
        .success();

    // Machine-level secret cannot authenticate the company webhook.
    assert_eq!(
        receiver
            .request(
                "POST",
                "/hooks/inbound/company/acme/studio",
                b"{}",
                &[("Authorization", &format!("Bearer {SECRET}"))]
            )
            .0,
        401
    );
    assert_eq!(
        receiver
            .request(
                "POST",
                "/hooks/inbound/company/acme/studio",
                br#"{"invoice":99}"#,
                &[("Authorization", "Bearer acme-dedicated-bearer-token")]
            )
            .0,
        202
    );
    let relayed = events(&nats);
    assert_eq!(relayed.len(), 1);
    let origin = EventHome::Company(ProjectSlug::parse("acme").unwrap());
    assert_eq!(relayed[0].home, origin);
    assert_eq!(relayed[0].home_owner, EventHomeOwner::None);
    assert_eq!(relayed[0].event_type, "studio.invoice_saved");
    assert_eq!(
        relayed[0].extensions.get("inbound_verify"),
        Some(&serde_json::json!("bearer"))
    );
}
