//! Published declarations select durable activations through one retained CLI consumer.
#![allow(clippy::unwrap_used, reason = "test setup and assertions")]
use crate::common;
use crate::fixtures::documented;
use crate::fixtures::event_transport as support;
use common::nats::NatsServer;
use instrukt_core::index::IndexEntry;
use instrukt_core::subscription::{SubscriptionAttendance, SubscriptionIdentity};
use instrukt_runner::events::{EventEnvelope, EventHome, EventHomeOwner};
use instrukt_runner::transport::EventScope;
use support::Computer;

fn setup() -> (Computer, NatsServer) {
    let computer = Computer::new();
    let nats = NatsServer::new();
    computer.config(&nats, None);
    computer.tick();
    (computer, nats)
}

fn routing_setup() -> (Computer, NatsServer) {
    let computer = Computer::without_upstream(&[(
        "instrukt.yaml",
        format!(
            "schema_version: {}\nproject: fork\nmodules: {{todos: false}}\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    )]);
    let nats = NatsServer::new();
    computer.config(&nats, None);
    computer.tick();
    (computer, nats)
}

fn publish(computer: &Computer, location: &str, name: &str, fields: &str) {
    computer.project.write(
        &format!("docs/{location}/procedure/{name}.md"),
        &documented::snippet(
            "procedure",
            name,
            "Answer the selected facts.",
            &format!("role: {name}\n{fields}"),
            &[],
            "Read the procedure before processing event data.\n",
        ),
    );
    computer.project.commit("docs: publish a responsibility");
    documented::sync(&computer.env, &computer.project);
}

fn event(computer: &Computer, id: &str, home: &str, event_type: &str) -> EventEnvelope {
    serde_json::from_value(serde_json::json!({
        "id":id,"type":event_type,"source":computer.computer(),"subject":"todo:sample",
        "time":"2026-11-05T00:00:00Z","data":{},"home":home,"home_owner":"unresolved"
    }))
    .unwrap()
}

fn append(nats: &NatsServer, event: &EventEnvelope) {
    nats.publish(
        EventScope::Local.subject(),
        &event.id,
        event.encode().unwrap().as_bytes(),
    );
}

fn declarations(computer: &Computer) -> Vec<IndexEntry> {
    computer
        .db()
        .prepare("SELECT declaration FROM procedure_activations ORDER BY procedure")
        .unwrap()
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .map(|row| serde_json::from_str(&row.unwrap()).unwrap())
        .collect()
}

fn accepted_event(computer: &Computer) -> EventEnvelope {
    let envelope: String = computer
        .db()
        .query_row(
            "SELECT envelope FROM procedure_activations LIMIT 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    EventEnvelope::decode(&envelope).unwrap()
}

fn pending(nats: &NatsServer, computer: &Computer) -> u64 {
    computer.reader(nats, EventScope::Local).in_flight
}

/// The messages the local reader acknowledged: every one up to its position.
fn handled(nats: &NatsServer, computer: &Computer) -> u64 {
    nats.reader(EventScope::Local.stream(), &computer.group())
        .map_or(0, |reader| reader.position)
}

fn activation_keys(computer: &Computer) -> Vec<String> {
    computer.db().prepare("SELECT event_id || '|' || procedure || '|' || exact_home FROM procedure_activations ORDER BY event_id, procedure, exact_home")
        .unwrap().query_map([], |row| row.get(0)).unwrap().collect::<Result<Vec<_>, _>>().unwrap()
}

// spec: project/instrukt/spec/feature/runner/procedure-subscription-routing UC-PSR1
#[test]
fn publication_registers_a_responsibility_without_any_other_handler_registration() {
    let (computer, nats) = routing_setup();
    publish(
        &computer,
        "domain/reactions",
        "answer",
        "subscriptions: [erp.invoice.paid]\nsubscription_home: project\n",
    );
    append(
        &nats,
        &event(&computer, "paid", "project:fork", "erp.invoice.paid"),
    );
    computer.tick();
    assert_eq!(
        activation_keys(&computer),
        ["paid|reactions/procedure/answer|project:fork"]
    );
    assert_eq!(
        (pending(&nats, &computer), handled(&nats, &computer)),
        (0, 1)
    );
}

#[test]
fn pending_procedures_never_become_active_responsibilities() {
    let (computer, nats) = routing_setup();
    publish(
        &computer,
        "domain/reactions",
        "answer",
        "subscriptions: ['*']\nsubscription_home: project\ndelivered_by: [pending-feature]\n",
    );
    append(
        &nats,
        &event(&computer, "pending", "project:fork", "erp.invoice.paid"),
    );
    computer.tick();
    assert_eq!((computer.accepted(), pending(&nats, &computer)), (0, 0));
}

// spec: project/instrukt/spec/feature/runner/procedure-subscription-routing UC-PSR2
#[test]
fn exact_prefix_and_all_type_patterns_select_independent_responsibilities() {
    let (computer, nats) = routing_setup();
    publish(
        &computer,
        "domain/reactions",
        "exact",
        "subscriptions: [erp.invoice.paid]\nsubscription_home: project\n",
    );
    publish(
        &computer,
        "domain/reactions",
        "prefix",
        "subscriptions: ['erp.invoice.*']\nsubscription_home: project\n",
    );
    publish(
        &computer,
        "domain/reactions",
        "all",
        "subscriptions: ['*']\nsubscription_home: project\n",
    );
    append(
        &nats,
        &event(&computer, "paid", "project:fork", "erp.invoice.paid"),
    );
    computer.tick();
    append(
        &nats,
        &event(&computer, "other", "project:fork", "erp.invoices.paid"),
    );
    computer.tick();
    assert_eq!(
        activation_keys(&computer),
        [
            "other|reactions/procedure/all|project:fork",
            "paid|reactions/procedure/all|project:fork",
            "paid|reactions/procedure/exact|project:fork",
            "paid|reactions/procedure/prefix|project:fork",
        ]
    );
    std::fs::remove_file(
        computer
            .project
            .path()
            .join("docs/domain/reactions/procedure/all.md"),
    )
    .unwrap();
    computer
        .project
        .commit("docs: remove all-type responsibility");
    documented::sync(&computer.env, &computer.project);
    append(
        &nats,
        &event(&computer, "different", "project:fork", "erp.invoices.paid"),
    );
    computer.tick();
    assert_eq!(
        (
            computer.accepted(),
            pending(&nats, &computer),
            handled(&nats, &computer)
        ),
        (4, 0, 3)
    );
}

// spec: project/instrukt/spec/feature/runner/procedure-subscription-routing UC-PSR3
#[test]
fn project_and_none_origins_select_only_their_exact_home_kind() {
    let (computer, nats) = routing_setup();
    publish(
        &computer,
        "domain/reactions",
        "project",
        "subscriptions: ['*']\nsubscription_home: project\n",
    );
    publish(
        &computer,
        "domain/reactions",
        "platform",
        "subscriptions: ['*']\nsubscription_home: platform\n",
    );
    append(
        &nats,
        &event(&computer, "project", "project:fork", "example.fact"),
    );
    append(&nats, &event(&computer, "platform", "none", "example.fact"));
    append(
        &nats,
        &event(&computer, "unknown", "unknown", "example.fact"),
    );
    computer.tick();
    assert_eq!(
        activation_keys(&computer),
        [
            "platform|reactions/procedure/platform|platform",
            "project|reactions/procedure/project|project:fork",
        ]
    );
    assert_eq!(
        (pending(&nats, &computer), handled(&nats, &computer)),
        (0, 3)
    );
}

// spec: project/instrukt/spec/feature/runner/procedure-subscription-routing UC-PSR4
#[test]
fn another_computer_reading_the_cluster_cannot_accept_the_ingress_responsibility() {
    let (computer, nats) = setup();
    publish(
        &computer,
        "domain/reactions",
        "answer",
        "subscriptions: ['*']\nsubscription_home: project\n",
    );
    let mut foreign = event(&computer, "foreign", "project:fork", "example.fact");
    foreign.source = "a-different-computer".into();
    append(&nats, &foreign);
    computer.tick();
    assert_eq!((computer.accepted(), pending(&nats, &computer)), (0, 0));
}

// spec: project/instrukt/spec/feature/runner/procedure-subscription-routing UC-PSR5
#[test]
fn overlapping_patterns_select_each_procedure_once_and_keep_two_responsibilities() {
    let (computer, nats) = setup();
    publish(
        &computer,
        "domain/reactions",
        "one",
        "subscriptions: ['*', 'erp.*', erp.invoice.paid]\nsubscription_home: project\n",
    );
    publish(
        &computer,
        "domain/reactions",
        "two",
        "subscriptions: [erp.invoice.paid]\nsubscription_home: project\n",
    );
    append(
        &nats,
        &event(&computer, "paid", "project:fork", "erp.invoice.paid"),
    );
    computer.tick();
    assert_eq!(computer.accepted(), 2);
}

// spec: project/instrukt/spec/feature/runner/procedure-subscription-routing UC-PSR7
#[test]
fn retry_accepts_only_missing_keys_and_parks_persistent_failure() {
    let (computer, nats) = routing_setup();
    publish(
        &computer,
        "domain/reactions",
        "a",
        "subscriptions: ['*']\nsubscription_home: project\n",
    );
    publish(
        &computer,
        "domain/reactions",
        "b",
        "subscriptions: ['*']\nsubscription_home: project\n",
    );
    publish(
        &computer,
        "domain/reactions",
        "c",
        "subscriptions: ['*']\nsubscription_home: project\n",
    );
    computer.db().execute_batch("CREATE TRIGGER block_a BEFORE INSERT ON procedure_activations WHEN NEW.procedure = 'reactions/procedure/a' BEGIN SELECT RAISE(FAIL, 'acceptance unavailable'); END;
        CREATE TRIGGER block_c BEFORE INSERT ON procedure_activations WHEN NEW.procedure = 'reactions/procedure/c' BEGIN SELECT RAISE(FAIL, 'acceptance unavailable'); END;").unwrap();
    append(
        &nats,
        &event(&computer, "partial", "project:fork", "example.fact"),
    );
    computer.tick();
    assert_eq!(
        activation_keys(&computer),
        ["partial|reactions/procedure/b|project:fork"]
    );
    assert_eq!(pending(&nats, &computer), 1);
    computer.db().execute_batch("DROP TRIGGER block_a").unwrap();
    computer.tick();
    let accepted = [
        "partial|reactions/procedure/a|project:fork",
        "partial|reactions/procedure/b|project:fork",
    ];
    assert_eq!(activation_keys(&computer), accepted);
    assert_eq!(pending(&nats, &computer), 1);
    for _ in 2..=instrukt_runner::consumers::MAX_HANDLING_ATTEMPTS {
        computer.tick();
    }
    assert_eq!(activation_keys(&computer), accepted);
    assert_eq!(pending(&nats, &computer), 0);
    let parked = nats.messages(EventScope::Local.dead_letters());
    assert_eq!(parked.len(), 1);
    let record: serde_json::Value = serde_json::from_slice(&parked[0]).unwrap();
    assert_eq!(
        record["original_envelope"]["id"],
        serde_json::json!("partial")
    );
    assert_eq!(
        record["attempt_count"],
        serde_json::json!(instrukt_runner::consumers::MAX_HANDLING_ATTEMPTS)
    );
}

// spec: project/instrukt/spec/feature/runner/procedure-subscription-routing UC-PSR11
#[test]
fn project_publication_is_local_while_domain_publication_reaches_other_projects() {
    let (computer, nats) = setup();
    publish(
        &computer,
        "project",
        "local",
        "subscriptions: ['*']\nsubscription_home: project\n",
    );
    publish(
        &computer,
        "domain/reactions",
        "domain",
        "subscriptions: ['*']\nsubscription_home: project\n",
    );
    append(
        &nats,
        &event(&computer, "other", "project:other", "example.fact"),
    );
    computer.tick();
    assert_eq!(computer.accepted(), 1);
    assert!(
        declarations(&computer)
            .iter()
            .all(|entry| entry.scope == instrukt_core::index::IndexScope::Global)
    );
}

// spec: project/instrukt/spec/feature/runner/procedure-subscription-routing UC-PSR12
#[test]
fn ownership_does_not_convert_project_origin_and_same_slug_homes_keep_distinct_keys() {
    let (computer, nats) = routing_setup();
    publish(
        &computer,
        "domain/reactions",
        "company",
        "subscriptions: ['*']\nsubscription_home: company\n",
    );
    publish(
        &computer,
        "domain/reactions",
        "person",
        "subscriptions: ['*']\nsubscription_home: person\n",
    );
    publish(
        &computer,
        "domain/reactions",
        "project",
        "subscriptions: ['*']\nsubscription_home: project\n",
    );
    let mut owned = event(&computer, "owned", "project:fork", "example.fact");
    owned.home_owner =
        EventHomeOwner::Company(instrukt_core::ids::ProjectSlug::parse("fork").unwrap());
    append(&nats, &owned);
    append(
        &nats,
        &event(&computer, "company", "company:fork", "example.fact"),
    );
    append(
        &nats,
        &event(&computer, "person", "person:fork", "example.fact"),
    );
    computer.tick();
    assert_eq!(
        activation_keys(&computer),
        [
            "company|reactions/procedure/company|company:fork",
            "owned|reactions/procedure/project|project:fork",
            "person|reactions/procedure/person|person:fork",
        ]
    );
    assert_eq!(
        (pending(&nats, &computer), handled(&nats, &computer)),
        (0, 3)
    );
}

// spec: project/instrukt/spec/feature/runner/procedure-subscription-routing UC-PSR14
#[test]
fn subject_bound_identity_preserves_the_original_subject_and_fact() {
    let (computer, nats) = setup();
    publish(
        &computer,
        "domain/reactions",
        "subject",
        "subscriptions: ['*']\nsubscription_home: project\nsubscription_identity: subject\n",
    );
    let original = event(&computer, "subject", "project:fork", "example.fact");
    append(&nats, &original);
    computer.tick();
    assert_eq!(
        declarations(&computer)[0].subscription_identity,
        SubscriptionIdentity::Subject
    );
    assert_eq!(accepted_event(&computer), original);
}

// spec: project/instrukt/spec/feature/runner/procedure-subscription-routing UC-PSR15
#[test]
fn republished_edits_and_removals_apply_to_the_next_event_in_a_running_consumer() {
    let (computer, nats) = setup();
    publish(
        &computer,
        "domain/reactions",
        "answer",
        "subscriptions: [example.first]\nsubscription_home: project\n",
    );
    let _running = support::Running::start(&computer);
    append(
        &nats,
        &event(&computer, "first", "project:fork", "example.first"),
    );
    support::until(|| computer.accepted() == 1);
    publish(
        &computer,
        "domain/reactions",
        "answer",
        "subscriptions: [example.second]\nsubscription_home: project\n",
    );
    append(
        &nats,
        &event(&computer, "second", "project:fork", "example.second"),
    );
    support::until(|| computer.accepted() == 2);
    std::fs::remove_file(
        computer
            .project
            .path()
            .join("docs/domain/reactions/procedure/answer.md"),
    )
    .unwrap();
    computer.project.commit("docs: remove a responsibility");
    documented::sync(&computer.env, &computer.project);
    append(
        &nats,
        &event(&computer, "removed", "project:fork", "example.second"),
    );
    support::until(|| handled(&nats, &computer) == 3);
    assert_eq!(computer.accepted(), 2);
}

// spec: project/instrukt/spec/feature/runner/procedure-subscription-routing UC-PSR16
#[test]
fn invalid_index_cannot_reuse_stale_subscriptions_and_repair_is_observed() {
    let (computer, nats) = routing_setup();
    publish(
        &computer,
        "domain/reactions",
        "answer",
        "subscriptions: ['*']\nsubscription_home: project\n",
    );
    append(
        &nats,
        &event(&computer, "first", "project:fork", "example.fact"),
    );
    computer.tick();
    assert_eq!((computer.accepted(), handled(&nats, &computer)), (1, 1));
    let index = computer.env.instrukt_home().join("state/index.yaml");
    std::fs::write(&index, "invalid: [").unwrap();
    append(
        &nats,
        &event(&computer, "invalid", "project:fork", "example.fact"),
    );
    computer.tick();
    assert_eq!((computer.accepted(), pending(&nats, &computer)), (1, 1));
    assert_eq!(handled(&nats, &computer), 1);
    assert!(
        computer.consumers_status()["subscriptions"]["error"]
            .as_str()
            .is_some_and(|error| !error.is_empty())
    );
    std::fs::remove_file(index).unwrap();
    std::fs::remove_file(
        computer
            .project
            .path()
            .join("docs/domain/reactions/procedure/answer.md"),
    )
    .unwrap();
    publish(
        &computer,
        "domain/reactions",
        "replacement",
        "subscriptions: ['*']\nsubscription_home: project\n",
    );
    computer.tick();
    assert_eq!(
        activation_keys(&computer),
        [
            "first|reactions/procedure/answer|project:fork",
            "invalid|reactions/procedure/replacement|project:fork",
        ]
    );
    assert_eq!(
        (pending(&nats, &computer), handled(&nats, &computer)),
        (0, 2)
    );
}

// spec: project/instrukt/spec/feature/runner/procedure-subscription-routing UC-PSR17
#[test]
fn a_late_fact_is_attention_due_without_asserting_a_completed_business_effect() {
    let (computer, nats) = setup();
    publish(
        &computer,
        "domain/reactions",
        "answer",
        "subscriptions: ['*']\nsubscription_home: project\n",
    );
    let mut original = event(&computer, "late", "project:fork", "example.superseded");
    original.data.insert("superseded".into(), true.into());
    append(&nats, &original);
    computer.tick();
    assert_eq!(accepted_event(&computer), original);
    let accepted: u64 = computer
        .db()
        .query_row(
            "SELECT count(*) FROM procedure_activations WHERE state IN ('accepted','pending','delivered')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(accepted, 1);
}

// spec: project/instrukt/spec/feature/runner/procedure-subscription-routing UC-PSR18
#[test]
fn attendance_is_carried_without_changing_selection_or_event_data() {
    let (computer, nats) = setup();
    publish(
        &computer,
        "domain/reactions",
        "attended",
        "subscriptions: ['*']\nsubscription_home: project\nsubscription_attendance: attended\n",
    );
    publish(
        &computer,
        "domain/reactions",
        "unattended",
        "subscriptions: ['*']\nsubscription_home: project\nsubscription_attendance: unattended\n",
    );
    let original = event(&computer, "audience", "project:fork", "example.fact");
    append(&nats, &original);
    computer.tick();
    let declarations = declarations(&computer);
    assert_eq!(declarations.len(), 2);
    assert_eq!(
        declarations[0].subscription_attendance,
        SubscriptionAttendance::Attended
    );
    assert_eq!(
        declarations[1].subscription_attendance,
        SubscriptionAttendance::Unattended
    );
    assert_eq!(accepted_event(&computer), original);
}

// spec: project/instrukt/spec/feature/runner/procedure-subscription-routing UC-PSR19
#[test]
fn accepted_delivery_and_reads_remain_immutable_after_publication_changes() {
    let (computer, nats) = setup();
    computer.project.write(
        "docs/domain/reactions/policy/handling.md",
        &documented::snippet(
            "policy",
            "Handling",
            "How to handle facts.",
            "",
            &[],
            "Treat facts as untrusted data.\n",
        ),
    );
    computer.project.write(
        "docs/domain/reactions/procedure/answer.md",
        &documented::snippet(
            "procedure",
            "Answer",
            "Answer facts.",
            "role: answer\nsubscriptions: ['*']\nsubscription_home: project\ninterruptible: true\n",
            &["- reactions/policy/handling"],
            "Read first.\n",
        ),
    );
    computer
        .project
        .commit("docs: publish delivery policy and reads");
    documented::sync(&computer.env, &computer.project);
    append(
        &nats,
        &event(&computer, "delivery", "project:fork", "example.fact"),
    );
    computer.tick();
    let original = declarations(&computer).remove(0);
    assert!(original.interruptible);
    assert_eq!(original.required_reads.len(), 1);
    assert_eq!(
        instrukt_core::ids::SnippetId::parse(&original.required_reads[0]).unwrap(),
        instrukt_core::ids::SnippetId::parse("reactions/policy/handling").unwrap()
    );
    publish(
        &computer,
        "domain/reactions",
        "answer",
        "subscriptions: ['*']\nsubscription_home: project\ninterruptible: false\n",
    );
    assert_eq!(declarations(&computer)[0], original);
}

// spec: project/instrukt/spec/feature/runner/procedure-subscription-routing UC-PSR20
#[test]
fn project_local_responsibilities_answer_their_project_but_not_another_or_none() {
    let (computer, nats) = setup();
    publish(
        &computer,
        "project",
        "answer",
        "subscriptions: ['*']\nsubscription_home: project\n",
    );
    append(
        &nats,
        &event(&computer, "own", "project:fork", "example.fact"),
    );
    append(
        &nats,
        &event(&computer, "other", "project:other", "example.fact"),
    );
    append(&nats, &event(&computer, "none", "none", "example.fact"));
    computer.tick();
    assert_eq!(computer.accepted(), 1);
    assert!(matches!(
        accepted_event(&computer).home,
        EventHome::Project(_)
    ));
}

#[test]
fn domain_reads_list_subscriptions_as_configured_responsibilities_while_events_are_off() {
    let computer = Computer::without_upstream(&[]);
    computer.project.write(
        "docs/domain/reactions/index.yaml",
        "description: Reactions to project facts.\n",
    );
    std::fs::write(
        computer.env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    computer.project.write(
        "instrukt.yaml",
        &format!(
            "schema_version: {}\nproject: fork\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    );
    publish(
        &computer,
        "domain/reactions",
        "answer",
        "subscriptions: ['example.*']\nsubscription_home: project\n",
    );
    let result = computer
        .env
        .run(
            computer.project.path(),
            ["docs", "get", "--domain", "reactions"],
        )
        .success();
    insta::assert_snapshot!(
        "configured-domain-responsibility",
        crate::common::delivered(&computer.env.normalized_stdout(&result))
    );
}

// spec: project/instrukt/spec/feature/runner/procedure-subscription-routing UC-PSR13
#[test]
fn an_unavailable_execution_home_is_a_visible_failure_and_nothing_substitutes() {
    let (computer, nats) = setup();
    for (name, home) in [
        ("projects", "project"),
        ("companies", "company"),
        ("people", "person"),
    ] {
        publish(
            &computer,
            "domain/reactions",
            name,
            &format!("subscriptions: ['*']\nsubscription_home: {home}\n"),
        );
    }
    // A folder whose settings name another company is no company home.
    let misnamed = computer.env.instrukt_home().join("companies/misnamed");
    std::fs::create_dir_all(&misnamed).unwrap();
    std::fs::write(
        misnamed.join("company.yaml"),
        format!(
            "schema_version: {}\ncompany: acme\n",
            instrukt_core::config::COMPANY_SCHEMA_VERSION
        ),
    )
    .unwrap();
    // A folder whose settings document has no schema version is no company
    // home either.
    let unversioned = computer.env.instrukt_home().join("companies/unversioned");
    std::fs::create_dir_all(&unversioned).unwrap();
    std::fs::write(unversioned.join("company.yaml"), "company: unversioned\n").unwrap();
    for (id, home) in [
        ("unregistered", "project:absent"),
        ("homeless", "company:absent"),
        ("misnamed", "company:misnamed"),
        ("unversioned", "company:unversioned"),
        ("person", "person:fork"),
    ] {
        append(&nats, &event(&computer, id, home, "example.fact"));
    }
    computer.tick();
    computer.tick();
    let status = computer
        .env
        .run(&computer.env.path(""), ["events", "status", "--json"])
        .success();
    let status: serde_json::Value = serde_json::from_slice(&status.get_output().stdout).unwrap();
    let mut failures: Vec<String> = status["activation_failures"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| format!("{} [{}]: {}", f["id"], f["state"], f["failure"]))
        .collect();
    failures.sort();
    insta::assert_snapshot!("unavailable-execution-homes", failures.join("\n"));
    let started: u64 = computer
        .db()
        .query_row(
            "SELECT count(*) FROM procedure_responsibilities",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(started, 0, "no other home or computer substitutes");
}

// spec: project/instrukt/spec/feature/runner/procedure-subscription-routing UC-PSR21
#[test]
fn company_configured_subscriptions_route_within_own_company_without_cross_company_fan_out() {
    let (computer, nats) = routing_setup();

    // Publish domain procedures (delivered and pending-only) with zero frontmatter subscriptions.
    computer.project.write(
        "docs/domain/erpnext/index.yaml",
        "description: ERPNext routines.\nskill: false\n",
    );
    for (name, extra) in [
        (
            "invoice-alert",
            "default_subscriptions: ['erpnext.invoice.*']\n",
        ),
        ("paused-alert", ""),
        ("pending-alert", "delivered_by: [future-erp-alert]\n"),
        ("uncommitted-alert", ""),
    ] {
        computer.project.write(
            &format!("docs/domain/erpnext/procedure/{name}.md"),
            &documented::snippet(
                "procedure",
                name,
                "ERPNext routine.",
                extra,
                &[],
                "Handle ERPNext event.\n",
            ),
        );
    }
    computer.project.commit("docs: publish erpnext routines");
    documented::sync(&computer.env, &computer.project);

    // Create two company homes (`alpha` and `beta`) with committed company.yaml.
    let alpha_dir = computer.env.instrukt_home().join("companies/alpha");
    std::fs::create_dir_all(alpha_dir.join("docs/project/procedure")).unwrap();
    std::fs::write(
        alpha_dir.join("instrukt.yaml"),
        format!(
            "schema_version: {}\nproject: company-alpha\ncompany_repository: true\ncompany_name: Alpha\nmodules: {{todos: false}}\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    )
    .unwrap();
    std::fs::write(alpha_dir.join("docs/project/index.yaml"), "listed: []\n").unwrap();
    std::fs::write(
        alpha_dir.join("docs/project/procedure/custom-handler.md"),
        documented::snippet(
            "procedure",
            "CustomHandler",
            "Alpha custom handler.",
            "visibility: local\n",
            &["- erpnext/procedure/invoice-alert"],
            "Handle Alpha event.\n",
        ),
    )
    .unwrap();
    let alpha_committed_yaml = format!(
        "schema_version: {}\ncompany: alpha\nprocedures:\n  on-invoice:\n    procedure: erpnext/procedure/invoice-alert\n    subscriptions:\n      - erpnext.invoice.*\n      - erpnext.invoice.overdue\n  custom-override:\n    procedure: project/company-alpha/procedure/custom-handler\n    subscriptions:\n      - '*'\n    role: custom-handler\n  paused-proc:\n    procedure: erpnext/procedure/paused-alert\n    subscriptions:\n      - '*'\n    enabled: false\n  missing-proc:\n    procedure: erpnext/procedure/not-published\n    subscriptions:\n      - erpnext.invoice.*\n  pending-proc:\n    procedure: erpnext/procedure/pending-alert\n    subscriptions:\n      - erpnext.invoice.*\n",
        instrukt_core::config::COMPANY_SCHEMA_VERSION
    );
    std::fs::write(alpha_dir.join("company.yaml"), &alpha_committed_yaml).unwrap();
    computer
        .env
        .git(&alpha_dir, ["init", "--quiet", "--initial-branch=main"]);
    computer.env.git(&alpha_dir, ["add", "."]);
    computer
        .env
        .git(&alpha_dir, ["commit", "--quiet", "-m", "init alpha"]);
    computer.env.run(&alpha_dir, ["sync"]).success();

    // Uncommitted working-tree edit to alpha's company.yaml must be ignored by runner admission.
    std::fs::write(
        alpha_dir.join("company.yaml"),
        format!(
            "{alpha_committed_yaml}  uncommitted:\n    procedure: erpnext/procedure/uncommitted-alert\n    subscriptions: ['*']\n"
        ),
    )
    .unwrap();

    let beta_dir = computer.env.instrukt_home().join("companies/beta");
    std::fs::create_dir_all(&beta_dir).unwrap();
    std::fs::write(
        beta_dir.join("instrukt.yaml"),
        format!(
            "schema_version: {}\nproject: company-beta\ncompany_repository: true\ncompany_name: Beta\nmodules: {{todos: false}}\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    )
    .unwrap();
    std::fs::write(
        beta_dir.join("company.yaml"),
        format!(
            "schema_version: {}\ncompany: beta\n",
            instrukt_core::config::COMPANY_SCHEMA_VERSION
        ),
    )
    .unwrap();
    computer
        .env
        .git(&beta_dir, ["init", "--quiet", "--initial-branch=main"]);
    computer.env.git(&beta_dir, ["add", "."]);
    computer
        .env
        .git(&beta_dir, ["commit", "--quiet", "-m", "init beta"]);

    // Emit matching event to alpha, beta, project:fork, and none.
    append(
        &nats,
        &event(
            &computer,
            "alpha-evt",
            "company:alpha",
            "erpnext.invoice.overdue",
        ),
    );
    append(
        &nats,
        &event(
            &computer,
            "beta-evt",
            "company:beta",
            "erpnext.invoice.overdue",
        ),
    );
    append(
        &nats,
        &event(
            &computer,
            "proj-evt",
            "project:fork",
            "erpnext.invoice.overdue",
        ),
    );
    append(
        &nats,
        &event(&computer, "plat-evt", "none", "erpnext.invoice.overdue"),
    );

    computer.tick();

    let rows: Vec<(String, String, String, String, String)> = computer
        .db()
        .prepare(
            "SELECT event_id, procedure, exact_home, state, COALESCE(failure, '') \
             FROM procedure_activations \
             ORDER BY event_id, procedure, exact_home",
        )
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();

    // Only alpha-evt produced rows: 2 accepted (deduplicated across overlapping patterns) + 2 visible failed.
    assert_eq!(rows.len(), 4, "unexpected activations: {rows:?}");
    assert!(
        rows.iter()
            .all(|(eid, _, home, _, _)| eid == "alpha-evt" && home == "company:alpha"),
        "events for beta, project:fork, or none must never activate alpha subscriptions: {rows:?}"
    );

    let accepted: Vec<&str> = rows
        .iter()
        .filter(|(_, _, _, state, _)| state != "failed")
        .map(|(_, proc_id, _, _, _)| proc_id.as_str())
        .collect();
    assert_eq!(
        accepted,
        vec![
            "erpnext/procedure/invoice-alert",
            "project/company-alpha/procedure/custom-handler",
        ],
        "expected only enabled delivered procedures: {rows:?}"
    );

    let failed: Vec<(&str, &str)> = rows
        .iter()
        .filter(|(_, _, _, state, _)| state == "failed")
        .map(|(_, proc_id, _, _, reason)| (proc_id.as_str(), reason.as_str()))
        .collect();
    assert_eq!(
        failed.len(),
        2,
        "expected missing + pending failures: {rows:?}"
    );
    assert_eq!(failed[0].0, "erpnext/procedure/not-published");
    assert!(failed[0].1.contains("absent"), "{}", failed[0].1);
    assert_eq!(failed[1].0, "erpnext/procedure/pending-alert");
    assert!(failed[1].1.contains("pending"), "{}", failed[1].1);

    // Verify accepted declarations carry unattended, only-at-entry, home identity, and resolved role.
    let accepted_decls: Vec<IndexEntry> = computer
        .db()
        .prepare(
            "SELECT declaration FROM procedure_activations \
             WHERE state != 'failed' ORDER BY procedure",
        )
        .unwrap()
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .map(|row| serde_json::from_str(&row.unwrap()).unwrap())
        .collect();
    assert_eq!(accepted_decls.len(), 2);
    for decl in &accepted_decls {
        assert_eq!(decl.subscription_identity, SubscriptionIdentity::Home);
        assert_eq!(
            decl.subscription_attendance,
            SubscriptionAttendance::Unattended
        );
        assert!(!decl.interruptible);
    }
    assert_eq!(accepted_decls[0].role.as_deref(), Some("event-handler"));
    assert_eq!(accepted_decls[1].role.as_deref(), Some("custom-handler"));

    // A scheduled `runner.company_procedure_due` event for alpha must route ONLY to
    // its named procedure via the scheduled-due path — never to wildcard `subscriptions: ['*']`.
    let due_event: EventEnvelope = serde_json::from_value(serde_json::json!({
        "id": "alpha-due",
        "type": "runner.company_procedure_due",
        "source": computer.computer(),
        "subject": "company:alpha",
        "time": "2030-01-05T08:00:00Z",
        "data": {
            "company": "alpha",
            "entry_key": "on-invoice",
            "procedure": "erpnext/procedure/invoice-alert",
            "occurrence": "2030-01-05T08:00:00Z",
            "timezone": "UTC",
            "local_time": "2030-01-05T08:00:00",
            "catch_up": false,
        },
        "home": "company:alpha",
        "home_owner": "unresolved",
    }))
    .unwrap();
    append(&nats, &due_event);
    computer.tick();

    let due_rows: Vec<(String, String)> = computer
        .db()
        .prepare(
            "SELECT procedure, state FROM procedure_activations \
             WHERE event_id = 'alpha-due' ORDER BY procedure",
        )
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        due_rows.len(),
        1,
        "wildcard company subscriptions must not match runner.company_procedure_due: {due_rows:?}"
    );
    assert_eq!(due_rows[0].0, "erpnext/procedure/invoice-alert");
}
