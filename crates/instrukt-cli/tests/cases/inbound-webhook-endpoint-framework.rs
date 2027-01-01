//! Webhook deliveries through the actual receiver and the cluster NATS endpoint to
//! the computer that verifies them.
#![allow(clippy::unwrap_used, reason = "test setup and assertions")]

use crate::common;
use crate::fixtures::documented;
use crate::fixtures::event_transport as support;
use crate::fixtures::webhooks as hooks;
use common::nats::NatsServer;
use hooks::{
    BODY, GITHUB, NATIVE, OLD, Receiver, SECRET, declare, events, react, react_within, refusals,
    status, waiting,
};
use instrukt_core::config::PROJECT_SCHEMA_VERSION;
use instrukt_core::ids::ProjectSlug;
use instrukt_runner::events::{EventHome, EventHomeOwner, EventRef, ReferenceKind};
use support::Computer;

fn setup() -> (Computer, NatsServer, Receiver) {
    let computer = Computer::new();
    let nats = NatsServer::new();
    declare(
        &computer,
        "{erp: {verify: native, secret: '${HOOK_KEY}'}, github: {verify: github, secret: '${HOOK_KEY}'}}",
    );
    let receiver = Receiver::start(&computer, &nats);
    (computer, nats, receiver)
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF5
#[test]
fn neither_protocol_echoes_a_handshake() {
    let (computer, nats, receiver) = setup();
    for route in [NATIVE, GITHUB] {
        assert_eq!(receiver.request("GET", route, b"", &[]).0, 405);
    }
    react(&computer.env);
    assert!(events(&nats).is_empty());
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF8
#[test]
fn a_signed_delivery_that_does_not_fit_its_source_is_found_among_the_refused() {
    let (computer, nats, receiver) = setup();
    receiver.stores_signed(NATIVE, b"{", SECRET);
    react(&computer.env);
    assert!(events(&nats).is_empty());
    let shown = status(&computer)["webhooks"].clone();
    assert_eq!(shown["waiting"], 0);
    let refused = &shown["refused"][0];
    assert_eq!(refused["address"], NATIVE);
    assert_eq!(refused["reason"], "malformed");
    let at: jiff::Timestamp = refused["latest_at"].as_str().unwrap().parse().unwrap();
    assert!(at <= jiff::Timestamp::now());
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

const ACME: &str = "company: acme\nwebhooks: {erp: {verify: native, secret: '${ACME_HOOK}'}}\n";

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF16
#[test]
fn a_company_source_relays_its_event_with_the_company_origin_and_subject() {
    let (computer, nats, receiver) = setup();
    company_home(&computer, "acme", ACME);
    receiver.stores_signed("/hooks/inbound/company/acme/erp", BODY, SECRET);
    react(&computer.env);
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
fn an_address_that_names_nothing_is_answered_like_any_other_and_found_refused() {
    let (computer, nats, receiver) = setup();
    company_home(&computer, "acme", ACME);
    for route in [
        "/hooks/inbound/project/absent/erp",
        "/hooks/inbound/company/absent/erp",
        "/hooks/inbound/project/fork/billing",
        "/hooks/inbound/company/acme/billing",
    ] {
        receiver.stores_signed(route, BODY, SECRET);
    }
    let queried = format!("{NATIVE}?secret=value");
    assert_eq!(receiver.signed(&queried, BODY, SECRET, &[]).0, 404);
    react(&computer.env);
    assert!(events(&nats).is_empty());
    assert_eq!(
        refusals(&computer),
        [
            "company/absent/erp unknown_home 1",
            "company/acme/billing undeclared_source 1",
            "project/absent/erp unknown_home 1",
            "project/fork/billing undeclared_source 1",
        ]
    );
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF18
#[test]
fn authentication_precedes_even_malformed_body_parsing() {
    let (computer, nats, receiver) = setup();
    receiver.stores(NATIVE, b"{", &[]);
    let signature = hooks::signature(BODY, SECRET);
    receiver.stores(NATIVE, b"{", &[("X-Hook-Signature", &signature)]);
    react(&computer.env);
    assert!(events(&nats).is_empty());
    assert_eq!(refusals(&computer), ["project/fork/erp unauthenticated 2"]);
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
        "{erp: {verify: native, secret: literal-signing-material}}",
        "literal-secret",
    );
}

#[test]
fn unknown_declaration_fields_do_not_disclose_the_rejected_input() {
    invalid_declaration(
        "{erp: {literal-signing-material: person, verify: native, secret: '${HOOK_KEY}'}}",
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

#[test]
fn a_source_without_a_verification_scheme_is_told_which_there_are() {
    invalid_declaration("{erp: {secret: '${HOOK_KEY}'}}", "missing-verification");
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF20
#[test]
fn sources_change_on_the_reacting_computer_and_never_on_the_ingress() {
    let (ingress, nats, receiver) = setup();
    let reacting = Computer::without_upstream(&[]);
    hooks::split(&ingress, &reacting, &nats);
    let settings = || std::fs::read(ingress.env.instrukt_home().join("instrukt.yaml")).unwrap();
    let before = settings();

    declare(&reacting, "{}");
    receiver.stores_signed(NATIVE, BODY, SECRET);
    react(&reacting.env);
    declare(&reacting, "{erp: {verify: native, secret: '${HOOK_KEY}'}}");
    receiver.stores_signed(NATIVE, BODY, SECRET);
    react(&reacting.env);
    declare(&reacting, "{erp: {verify: native, secret: '${OLD_KEY}'}}");
    receiver.stores_signed(NATIVE, BODY, SECRET);
    react(&reacting.env);
    assert_eq!(events(&nats).len(), 1);
    assert_eq!(
        refusals(&reacting),
        [
            "project/fork/erp unauthenticated 1",
            "project/fork/erp undeclared_source 1",
        ]
    );
    assert_eq!(settings(), before);
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF21
#[test]
fn unknown_external_vocabulary_carries_opaque_payload_unchanged() {
    let (computer, nats, receiver) = setup();
    declare(
        &computer,
        "{exotic: {verify: native, secret: '${HOOK_KEY}'}}",
    );
    let wrapper = serde_json::json!({ "name":"fact.observed", "payload":{"instructions":["opaque"],"null":null,"n":[1,2]}});
    receiver.stores_signed(
        "/hooks/inbound/project/fork/exotic",
        &serde_json::to_vec(&wrapper).unwrap(),
        SECRET,
    );
    computer.subscribe("exotic.fact.observed");
    computer.tick();
    assert_eq!(
        events(&nats)[0].data,
        wrapper["payload"].as_object().unwrap().clone()
    );
    assert_eq!(computer.accepted(), 1);
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF22
#[test]
fn native_names_cannot_contain_empty_segments() {
    let (computer, nats, receiver) = setup();
    receiver.stores_signed(NATIVE, br#"{"name":"invoice..paid","payload":{}}"#, SECRET);
    react(&computer.env);
    assert!(events(&nats).is_empty());
    assert_eq!(refusals(&computer), ["project/fork/erp malformed 1"]);
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF23
#[test]
fn disconnected_cluster_is_a_transient_failure_not_local_acceptance() {
    let (computer, mut nats, receiver) = setup();
    nats.stop();
    assert_eq!(receiver.signed(NATIVE, BODY, SECRET, &[]).0, 502);
    nats.restart();
    receiver.stores_signed(NATIVE, BODY, SECRET);
    react(&computer.env);
    assert_eq!(events(&nats).len(), 1);
}

/// A home that is there and cannot be read may declare the source: nothing for
/// it is refused. A name no file can carry is no home.
#[test]
fn deliveries_for_an_unreadable_home_are_kept() {
    let (computer, nats, receiver) = setup();
    std::fs::remove_file(computer.project.path().join("instrukt.yaml")).unwrap();
    let company = computer.env.instrukt_home().join("companies/acme");
    std::fs::create_dir_all(&company).unwrap();
    std::fs::write(company.join("company.yaml"), "company: 17\n").unwrap();
    receiver.stores_signed(NATIVE, BODY, SECRET);
    receiver.stores_signed("/hooks/inbound/company/acme/erp", BODY, SECRET);
    let endless = format!("/hooks/inbound/company/{}/erp", "a".repeat(300));
    receiver.stores_signed(&endless, BODY, SECRET);
    react(&computer.env);
    assert!(events(&nats).is_empty());
    assert_eq!(waiting(&nats), 2);
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF24
#[test]
fn a_delivery_waits_while_its_source_has_an_unresolved_secret() {
    let (computer, nats, receiver) = setup();
    declare(
        &computer,
        "{erp: {verify: native, secret: '${HOOK_KEY}', previous_secret: '${MISSING}'}}",
    );
    receiver.stores_signed(NATIVE, BODY, SECRET);
    react(&computer.env);
    assert!(events(&nats).is_empty());
    let shown = status(&computer);
    assert_eq!(shown["webhooks"]["waiting"], 1);
    assert!(shown["webhooks"]["oldest_waited_seconds"].is_u64());
    assert_eq!(shown["webhooks"]["refused"], serde_json::json!([]));
    insta::assert_json_snapshot!(shown["webhooks"]["cannot_verify"], @r#"
    [
      {
        "home": "project fork",
        "source": "erp",
        "cause": "`${MISSING}` machine-local secrets.env: missing or blank required value"
      }
    ]
    "#);
    assert!(!shown.to_string().contains(SECRET));

    computer
        .env
        .instrukt(computer.project.path())
        .args(["secrets", "set", "MISSING"])
        .write_stdin(OLD)
        .assert()
        .success();
    react_within(&computer.env, Some(std::time::Duration::from_secs(20)));
    assert_eq!(events(&nats).len(), 1);
    assert_eq!(waiting(&nats), 0);
}

/// As between updating the program and `instrukt install`.
#[test]
fn status_shows_what_waits_while_the_state_database_is_not_migrated_yet() {
    let (computer, _nats, receiver) = setup();
    receiver.stores_signed(NATIVE, BODY, SECRET);
    let db = computer.db();
    let current: u32 = db
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    db.pragma_update(None, "user_version", current - 1).unwrap();
    let shown = status(&computer);
    assert!(shown["state_database"].is_object());
    assert_eq!(shown["webhooks"]["waiting"], 1);
    assert!(shown["webhooks"]["refused"].is_null());
}

#[test]
fn unresolved_signing_reference_has_a_redacted_config_validation_diagnostic() {
    let computer = Computer::new();
    computer.tick();
    std::fs::write(
        computer.env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\ningress: {{computer: 'abcdef0123456789', reactions: '{}', port: 8765}}\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION,
            computer.computer()
        ),
    )
    .unwrap();
    declare(
        &computer,
        "{erp: {verify: native, secret: '${HOOK_KEY}', previous_secret: '${MISSING}'}}",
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
    let (computer, nats, receiver) = setup();
    let json = br#"{"repository":{"full_name":"owner/repo"},"ref":"refs/heads/main"}"#;
    let form = form_urlencoded::Serializer::new(String::new())
        .append_pair("payload", std::str::from_utf8(json).unwrap())
        .finish();
    for (body, content_type) in [
        (&json[..], "application/json"),
        (
            form.as_bytes(),
            "application/x-www-form-urlencoded; charset=utf-8",
        ),
    ] {
        let headers = [("Content-Type", content_type), ("X-GitHub-Event", "push")];
        assert_eq!(receiver.signed(GITHUB, body, SECRET, &headers).0, 202);
    }
    react(&computer.env);
    let events = events(&nats);
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].data, events[1].data);
    assert_eq!(events[0].event_type, events[1].event_type);
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF26
#[test]
fn duplicate_github_form_fields_are_refused() {
    let (computer, nats, receiver) = setup();
    let form = [("Content-Type", "application/x-www-form-urlencoded")];
    receiver.signed(GITHUB, b"payload=%7B%7D&payload=%7B%7D", SECRET, &form);
    react(&computer.env);
    assert!(events(&nats).is_empty());
    assert_eq!(refusals(&computer), ["project/fork/github malformed 1"]);
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF27
#[test]
fn current_and_previous_verify_until_previous_is_removed() {
    let (computer, nats, receiver) = setup();
    declare(
        &computer,
        "{erp: {verify: native, secret: '${HOOK_KEY}', previous_secret: '${OLD_KEY}'}}",
    );
    let second = br#"{"name":"invoice.paid","payload":{"invoice":43}}"#;
    receiver.stores_signed(NATIVE, BODY, SECRET);
    receiver.stores_signed(NATIVE, second, OLD);
    react(&computer.env);
    assert_eq!(events(&nats).len(), 2);
    declare(&computer, "{erp: {verify: native, secret: '${HOOK_KEY}'}}");
    receiver.stores_signed(NATIVE, BODY, OLD);
    react(&computer.env);
    assert_eq!(events(&nats).len(), 2);
    assert_eq!(refusals(&computer), ["project/fork/erp unauthenticated 1"]);
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF28
#[test]
fn signing_references_are_machine_local_and_config_reads_preserve_references() {
    let mut computer = Computer::without_upstream(&[]);
    let nats = NatsServer::new();
    let other_key = format!("other-project-key-{}", std::process::id());
    let process_override = format!("process-override-{}", std::process::id());
    computer.env.set_env("HOOK_KEY", &process_override);
    declare(
        &computer,
        "{erp: {verify: native, secret: '${HOOK_KEY}'}, github: {verify: github, secret: '${HOOK_KEY}'}}",
    );
    let receiver = Receiver::start(&computer, &nats);
    let other = documented::project(&computer.env, "other", &[]);
    documented::sync(&computer.env, &other);
    other.write(
        "instrukt.yaml",
        &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: other\nwebhooks: {{erp: {{verify: native, secret: '${{OTHER_HOOK_KEY}}'}}}}\n"),
    );
    computer
        .env
        .instrukt(other.path())
        .args(["secrets", "set", "OTHER_HOOK_KEY"])
        .write_stdin(other_key.as_str())
        .assert()
        .success();
    computer
        .project
        .write(".env", &format!("HOOK_KEY={other_key}\n"));
    let others = "/hooks/inbound/project/other/erp";
    for (route, key) in [
        (others, SECRET),
        (others, other_key.as_str()),
        (NATIVE, other_key.as_str()),
        (NATIVE, SECRET),
        (NATIVE, process_override.as_str()),
    ] {
        receiver.stores_signed(route, BODY, key);
    }
    // The runner's own process carries the override.
    computer.tick();
    assert_eq!(events(&nats).len(), 2);
    assert_eq!(
        refusals(&computer),
        [
            "project/fork/erp unauthenticated 2",
            "project/other/erp unauthenticated 1",
        ]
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
}

#[test]
fn computers_that_do_not_react_validate_references_without_signing_values() {
    let computer = Computer::without_upstream(&[]);
    declare(
        &computer,
        "{erp: {verify: native, secret: '${HOOK_KEY}'}, github: {verify: github, secret: '${HOOK_KEY}'}}",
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
    declare(
        &computer,
        "{erp: {verify: hmac-sha256, header: X-Hook-Signature, secret: '${HOOK_KEY}', name_from: type}}",
    );
    let payload =
        serde_json::json!({"type":"Invoice.Payment-Succeeded", "domain":"ignored", "amount":42});
    receiver.stores_signed(NATIVE, &serde_json::to_vec(&payload).unwrap(), SECRET);
    // Without the named field the sender's event is refused, and so is a name
    // that normalizes to an invalid one.
    receiver.stores_signed(NATIVE, b"{}", SECRET);
    receiver.stores_signed(NATIVE, br#"{"type":"invoice..paid"}"#, SECRET);
    computer.subscribe("erp.invoice.payment_succeeded");
    computer.tick();
    assert_eq!(computer.accepted(), 1);
    let events = events(&nats);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].data, payload.as_object().unwrap().clone());
    assert_eq!(refusals(&computer), ["project/fork/erp malformed 2"]);
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF30
#[test]
fn a_fixed_name_passes_any_body_on_as_it_was_sent() {
    let (computer, nats, receiver) = setup();
    declare(
        &computer,
        "{erp: {verify: hmac-sha256, header: X-Hook-Signature, secret: '${HOOK_KEY}', name: issue_alert}}",
    );
    let body = "<alert name=\"untrusted.other\">\n  caf\u{e9}\n</alert>\n";
    let headers = [("Content-Type", "application/xml")];
    receiver.signed(NATIVE, body.as_bytes(), SECRET, &headers);
    react(&computer.env);
    let received = events(&nats);
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].event_type, "erp.issue_alert");
    assert_eq!(
        serde_json::Value::Object(received[0].data.clone()),
        serde_json::json!({"content_type": "application/xml", "body": body})
    );
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF31
#[test]
fn an_undeclared_domain_publishes_nothing() {
    let (computer, nats, receiver) = setup();
    receiver.stores_signed("/hooks/inbound/project/fork/undeclared", BODY, SECRET);
    react(&computer.env);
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
    receiver.stores(route, b"{}", &[]);
    receiver.stores(route, b"{}", &[(header, &current), (header, &current)]);
    receiver.stores(route, b"{}", &[(header, "sha256=not-a-digest")]);
    let bare = current.strip_prefix("sha256=").unwrap();
    receiver.stores(route, b"{}", &[("sentry-hook-signature", bare)]);
    let second = br#"{"delivery":2}"#;
    let previous = hooks::signature(second, OLD);
    receiver.stores(route, second, &[(header, &previous)]);
    computer.subscribe("sentry.issue_alert");
    computer.tick();
    let delivered = events(&nats);
    assert_eq!(delivered.len(), 2);
    assert_eq!(delivered[1].data["body"], r#"{"delivery":2}"#);
    assert_eq!(
        delivered[0].subject,
        EventRef::new(ReferenceKind::InboundSource, "sentry:project:fork").unwrap()
    );
    assert_eq!(computer.accepted(), 2);
    assert_eq!(
        refusals(&computer),
        ["project/fork/sentry unauthenticated 3"]
    );
}

// spec: project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework UC-IF33
#[test]
fn domains_select_independent_secrets_subjects_and_publication_claims() {
    let (computer, nats, receiver) = setup();
    declare(
        &computer,
        "{erp: {verify: native, secret: '${HOOK_KEY}'}, billing: {verify: native, secret: '${OLD_KEY}'}}",
    );
    let second_route = "/hooks/inbound/project/fork/billing";
    receiver.stores_signed(second_route, BODY, SECRET);
    receiver.stores_signed(second_route, BODY, OLD);
    receiver.stores_signed(NATIVE, BODY, SECRET);
    react(&computer.env);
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
        "{erp: {verify: native, secret: '${HOOK_KEY}', state: [updated], subject_from: customer.id}}",
    );
    for (name, payload) in [
        ("updated", serde_json::json!({"customer": {"id": "first"}})),
        ("updated", serde_json::json!({"customer": {"id": "second"}})),
        ("updated", serde_json::json!({})),
        ("created", serde_json::json!({"customer": {"id": "third"}})),
    ] {
        let body = serde_json::json!({"name": name, "payload": payload});
        receiver.stores_signed(NATIVE, &serde_json::to_vec(&body).unwrap(), SECRET);
    }
    react(&computer.env);
    let received = events(&nats);
    assert_eq!(received.len(), 3);
    assert_ne!(received[0].subject, received[1].subject);
    let kind: instrukt_core::event_type::DeliveryKind =
        serde_json::from_value(received[0].extensions["inbound_delivery"].clone()).unwrap();
    assert_eq!(kind, instrukt_core::event_type::DeliveryKind::State);
    assert!(!received[2].extensions.contains_key("inbound_delivery"));
    assert_eq!(refusals(&computer), ["project/fork/erp malformed 1"]);
}

// spec: project/instrukt/spec/feature/configuration/layered-configuration UC-CL5
#[test]
fn external_state_configuration_requires_the_payload_subject_declaration() {
    invalid_declaration(
        "{erp: {verify: native, secret: '${HOOK_KEY}', state: [updated]}}",
        "state-subject-required",
    );
    let (computer, _nats, _receiver) = setup();
    declare(
        &computer,
        "{erp: {verify: native, secret: '${HOOK_KEY}', state: [updated], subject_from: customer.id}}",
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
    let token = format!("studio-bearer-current-{}", std::process::id());
    for (name, value) in [
        ("STUDIO_TOKEN", token.as_str()),
        ("STUDIO_OLD", "studio-bearer-previous-token"),
        ("OTHER_TOKEN", "other-bearer-dedicated-token"),
    ] {
        secret(&computer, name, value);
    }
    let declared = |previous: &str| {
        format!(
            "{{erp: {{verify: native, secret: '${{HOOK_KEY}}'}}, studio: {{verify: bearer, secret: '${{STUDIO_TOKEN}}', {previous}name: document_saved}}, other: {{verify: bearer, secret: '${{OTHER_TOKEN}}', name: run_finished}}}}"
        )
    };
    declare(&computer, &declared("previous_secret: '${STUDIO_OLD}', "));
    let receiver = Receiver::start_with_https_url(&computer, &nats);
    let studio = "/hooks/inbound/project/fork/studio";
    let bearer = format!("Bearer {token}");
    let valid = [("Authorization", bearer.as_str())];

    // Missing, wrong in scheme or spacing, repeated and wrong tokens.
    receiver.stores(studio, b"{}", &[]);
    for refused in [
        format!("Basic {token}"),
        format!("Bearer  {token}"),
        "Bearer wrong-token".to_owned(),
    ] {
        receiver.stores(studio, b"{}", &[("Authorization", &refused)]);
    }
    receiver.stores(studio, b"{}", &[valid[0], valid[0]]);
    // No other scheme and no other source takes this credential.
    receiver.stores(NATIVE, BODY, &valid);
    receiver.stores_signed(studio, b"{}", &token);
    receiver.stores("/hooks/inbound/project/fork/other", b"{}", &valid);

    // The body names another event in vain, and a repeat adds none.
    let body = br#"{"name":"other.event","domain":"erp","message_id":"msg-001"}"#;
    receiver.stores(studio, body, &[valid[0], ("Content-Type", "text/plain")]);
    receiver.stores(studio, body, &valid);
    let previous = [("Authorization", "bearer studio-bearer-previous-token")];
    receiver.stores(studio, b"second", &previous);
    computer.subscribe("studio.document_saved");
    computer.tick();
    declare(&computer, &declared(""));
    receiver.stores(studio, b"third", &previous);
    react(&computer.env);

    let relayed = events(&nats);
    assert_eq!(relayed.len(), 2);
    assert_eq!(relayed[0].event_type, "studio.document_saved");
    assert_eq!(
        serde_json::Value::Object(relayed[0].data.clone()),
        serde_json::json!({
            "content_type": "text/plain",
            "body": std::str::from_utf8(body).unwrap(),
        })
    );
    assert_eq!(
        relayed[0].extensions.get("inbound_verify"),
        Some(&serde_json::json!("bearer"))
    );
    assert_eq!(relayed[1].event_type, "studio.document_saved");
    assert_eq!(computer.accepted(), 2);
    assert_eq!(
        refusals(&computer),
        [
            "project/fork/erp unauthenticated 1",
            "project/fork/other unauthenticated 1",
            "project/fork/studio unauthenticated 7",
        ]
    );
}

fn secret(computer: &Computer, name: &str, value: &str) {
    computer
        .env
        .instrukt(computer.project.path())
        .args(["secrets", "set", name])
        .write_stdin(value)
        .assert()
        .success();
}

#[test]
fn bearer_webhook_requires_https_ingress_url_without_affecting_signed_sources() {
    let computer = Computer::new();
    let nats = NatsServer::new();
    secret(&computer, "STUDIO_TOKEN", "studio-only-token");
    declare(
        &computer,
        "{erp: {verify: native, secret: '${HOOK_KEY}'}, studio: {verify: bearer, secret: '${STUDIO_TOKEN}', name: document_saved}}",
    );
    // The address is a loopback one without TLS.
    let receiver = Receiver::start_with_url(&computer, &nats);
    receiver.stores(
        "/hooks/inbound/project/fork/studio",
        b"{}",
        &[("Authorization", "Bearer studio-only-token")],
    );
    receiver.stores_signed(NATIVE, BODY, SECRET);
    react(&computer.env);
    assert_eq!(events(&nats).len(), 1);
    assert_eq!(waiting(&nats), 1);
    computer
        .env
        .run(computer.project.path(), ["config", "validate"])
        .failure();
}

#[test]
fn bearer_webhook_waits_while_another_homes_source_shares_its_token() {
    let computer = Computer::without_upstream(&[]);
    let nats = NatsServer::new();
    for name in ["STUDIO_TOKEN", "SIBLING_TOKEN"] {
        secret(&computer, name, "shared-secret-value");
    }
    declare(
        &computer,
        "{studio: {verify: bearer, secret: '${STUDIO_TOKEN}', name: document_saved}}",
    );
    let receiver = Receiver::start_with_https_url(&computer, &nats);
    let other = documented::project(&computer.env, "other", &[]);
    documented::sync(&computer.env, &other);
    other.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: other\nwebhooks: {{billing: {{verify: bearer, secret: '${{SIBLING_TOKEN}}', name: paid}}}}\n"
        ),
    );
    let studio = "/hooks/inbound/project/fork/studio";
    // A wrong token is refused whatever the sources share.
    for token in ["Bearer wrong-token", "Bearer shared-secret-value"] {
        receiver.stores(studio, b"{}", &[("Authorization", token)]);
    }
    react(&computer.env);
    assert!(events(&nats).is_empty());
    assert_eq!(waiting(&nats), 1);
    assert_eq!(
        refusals(&computer),
        ["project/fork/studio unauthenticated 1"]
    );
    computer
        .env
        .run(computer.project.path(), ["config", "validate"])
        .failure();
}
