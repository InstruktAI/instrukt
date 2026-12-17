//! One generic matcher accepts durable responsibilities. Runtime delivery is separate.

use std::sync::Arc;

use instrukt_core::config::Admitted;
use instrukt_core::home::Home;
use instrukt_core::index::{DroppedEntry, GlobalIndex, IndexEntries, IndexEntry, IndexScope};
use instrukt_core::publication::PublishedRecord;
use instrukt_core::state_db::rusqlite::params;
use instrukt_core::subscription::SubscriptionHome;
use serde_json::json;

use super::{Consumer, Interest, ReactionError};
use crate::events::{EventHome, TypePattern};
use crate::state::{self, RunnerState, StateError};
use crate::transport::EventScope;

pub(crate) const ACTIVATION_CONSUMER: &str = "procedure-activation";

fn failure(error: &dyn std::fmt::Display) -> ReactionError {
    ReactionError {
        stage: "activation-acceptance".into(),
        detail: error.to_string(),
    }
}

/// The published subscriptions, read entry by entry: each active one with its
/// patterns, and each entry that was dropped, named with why.
pub(crate) struct Subscriptions {
    pub selected: Vec<(IndexEntry, Vec<TypePattern>)>,
    pub dropped: Vec<DroppedEntry>,
}

/// Reload per event rather than retaining a cache: an unreadable generation can
/// never leave a stale set in memory. An entry that cannot be decoded, or that
/// is no valid subscription, is dropped and named; every other one stays
/// active. An index that cannot be read as a whole is a failure, never empty.
pub(crate) fn subscriptions(home: &Home) -> Result<Subscriptions, ReactionError> {
    let index = GlobalIndex::load_entries(home).map_err(|error| {
        tracing::warn!(event = "subscriptions_cleared", error = %error, "publication index unreadable; active subscriptions cleared");
        failure(&error)
    })?;
    let index = match index {
        Some(index) => index,
        None if PublishedRecord::load_all(home)
            .map_err(|error| failure(&error))?
            .is_empty() =>
        {
            IndexEntries::default()
        }
        None => {
            tracing::warn!(
                event = "subscriptions_cleared",
                "publication index absent; active subscriptions cleared"
            );
            return Err(failure(
                &"publication index absent; active subscriptions cleared",
            ));
        }
    };
    let mut dropped = index.dropped;
    let mut selected = Vec::new();
    for entry in index
        .entries
        .into_iter()
        .filter(|entry| !entry.subscriptions.is_empty() && entry.delivered_by.is_empty())
    {
        let patterns = instrukt_core::subscription::subscriber_patterns(&entry);
        match patterns {
            Ok(patterns) => selected.push((entry, patterns)),
            Err(reason) => dropped.push(DroppedEntry {
                id: Some(entry.id.to_string()),
                reason,
            }),
        }
    }
    for entry in &dropped {
        tracing::warn!(event = "subscription_dropped", procedure = ?entry.id, reason = %entry.reason);
    }
    Ok(Subscriptions { selected, dropped })
}

fn exact_home(entry: &IndexEntry, origin: &EventHome) -> Option<String> {
    match (entry.subscription_home?, origin) {
        (SubscriptionHome::Platform, EventHome::None) => Some("platform".into()),
        (SubscriptionHome::Project, EventHome::Project(project))
            if entry.scope == IndexScope::Global || &entry.source_project == project =>
        {
            Some(format!("project:{project}"))
        }
        (SubscriptionHome::Company, EventHome::Company(company)) => {
            Some(format!("company:{company}"))
        }
        (SubscriptionHome::Person, EventHome::Person(person)) => Some(format!("person:{person}")),
        _ => None,
    }
}

pub(crate) fn consumer(
    home: &Home,
    state: &RunnerState,
    wakeup: tokio::sync::mpsc::Sender<()>,
) -> Result<Consumer, crate::events::TypePatternError> {
    let home = home.clone();
    let state = state.clone();
    Ok(Consumer {
        name: ACTIVATION_CONSUMER.into(),
        interest: Interest {
            patterns: vec![TypePattern::parse("*")?],
            own_computer_only: true,
            external_on_reacting: true,
            subject_kinds: Vec::new(),
            home_kinds: Vec::new(),
        },
        scopes: vec![EventScope::Local, EventScope::Cluster],
        reaction: Arc::new(move |event, now| {
            if event.home == EventHome::Unknown
                || event.event_type == crate::maintenance::UpkeepArea::DiskHeadroom.stalled_type()
                || event.event_type == crate::maintenance::UpkeepArea::DiskHeadroom.recovered_type()
            {
                return Ok(json!({"activations": 0}));
            }
            let subscriptions = subscriptions(&home)?.selected;
            let admitted = match instrukt_core::config::served(&home) {
                Some(admitted) => admitted,
                None => Arc::new(
                    Admitted::load(&home)
                        .map_err(|error| failure(&error))?
                        .generation,
                ),
            };
            if !events_admitted_for(&admitted, &event.home) {
                return Ok(json!({"activations": 0}));
            }
            let envelope = event.encode().map_err(|error| failure(&error))?;
            let mut accepted = 0;
            let mut changed = false;
            let mut failed = None;
            for (procedure, patterns) in &subscriptions {
                let Some(exact_home) = exact_home(procedure, &event.home) else {
                    continue;
                };
                if !patterns
                    .iter()
                    .any(|pattern| pattern.matches(&event.event_type))
                {
                    continue;
                }
                // Each keyed acceptance is independently durable. One failure must
                // not suppress another responsibility, and retries reuse prior keys.
                let result: Result<bool, StateError> = state.write(|tx| {
                    let path = state::db_path(tx);
                    let declaration = serde_json::to_string(procedure).map_err(|error| state::invalid(&path, error))?;
                    let catalog=crate::events::EventCatalog::builtin().map_err(|e|state::invalid(&path,e))?;
                    let kind=catalog.get(&event.event_type).map(|d|d.delivery_kind).unwrap_or_else(||if event.extensions.get("inbound_delivery").and_then(serde_json::Value::as_str)==Some("state"){instrukt_core::event_type::DeliveryKind::State}else{instrukt_core::event_type::DeliveryKind::Occurrence});
                    let inserted=tx.execute("INSERT INTO procedure_activations (event_id, procedure, exact_home, envelope, declaration, accepted_at, state,delivery_kind,subject,event_type) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'accepted',?7,?8,?9) ON CONFLICT(event_id, procedure, exact_home) DO NOTHING", params![event.id, procedure.id.as_str(), exact_home, envelope, declaration, now.to_string(),if kind==instrukt_core::event_type::DeliveryKind::State{"state"}else{"occurrence"},event.subject.to_string(),event.event_type]).map_err(state::sql(&path))?;
                    if kind==instrukt_core::event_type::DeliveryKind::State {supersede(tx,event,procedure.id.as_str(),&exact_home)?;}

                    Ok(inserted>0)
                });
                match result {
                    Ok(created) => {
                        accepted += 1;
                        changed |= created;
                    }
                    Err(error) => {
                        tracing::warn!(event = "activation_acceptance_failed", procedure = %procedure.id, home = %exact_home, error = %error);
                        failed = Some(failure(&error));
                    }
                }
            }
            if changed {
                match wakeup.try_send(()) {
                    Ok(()) | Err(tokio::sync::mpsc::error::TrySendError::Full(())) => {} // One wake already accounts for all durable pending input.
                    Err(tokio::sync::mpsc::error::TrySendError::Closed(())) => tracing::debug!(
                        event = "activation_coordinator_stopped",
                        "accepted activations remain durable for the next invocation"
                    ),
                }
            }
            match failed {
                Some(error) => Err(error),
                None => Ok(json!({"activations": accepted})),
            }
        }),
    })
}

/// Whether activation `a` is still replaceable, as an SQL condition over the
/// alias `a`: accepted or pending, with no runtime input selected, accepted
/// or entered and no delivery selected without a target. Anything else is
/// frozen for handover or has ended.
pub(crate) const REPLACEABLE: &str = "a.state IN ('accepted','pending') AND NOT EXISTS (SELECT 1 FROM standing_deliveries d JOIN runtime_inputs i ON i.input_id=d.input_id WHERE d.event_id=a.event_id AND d.procedure=a.procedure AND d.exact_home=a.exact_home AND i.state IN ('selected','accepted','entered')) AND NOT EXISTS (SELECT 1 FROM standing_deliveries d WHERE d.event_id=a.event_id AND d.procedure=a.procedure AND d.exact_home=a.exact_home AND d.state='selected' AND d.target IS NULL)";

/// Only unselected input is replaceable. Selected/accepted runtime messages are immutable.
fn supersede(
    tx: &instrukt_core::state_db::rusqlite::Transaction<'_>,
    event: &crate::events::EventEnvelope,
    procedure: &str,
    home: &str,
) -> Result<(), StateError> {
    let path = state::db_path(tx);
    let mut q=tx.prepare(&format!("SELECT a.event_id,a.envelope FROM procedure_activations a WHERE a.procedure=?1 AND a.exact_home=?2 AND a.subject=?3 AND a.event_type=?4 AND a.delivery_kind='state' AND {REPLACEABLE} ORDER BY a.rowid")).map_err(state::sql(&path))?;
    let rows = q
        .query_map(
            params![procedure, home, event.subject.to_string(), event.event_type],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .map_err(state::sql(&path))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(state::sql(&path))?;
    let mut newest = None;
    for (id, envelope) in &rows {
        let parsed =
            crate::events::EventEnvelope::decode(envelope).map_err(|e| state::invalid(&path, e))?;
        if newest
            .as_ref()
            .is_none_or(|(_, time)| parsed.time.timestamp() >= *time)
        {
            newest = Some((id.clone(), parsed.time.timestamp()));
        }
    }
    for (id, _) in rows {
        if newest.as_ref().is_some_and(|(latest, _)| latest != &id) {
            end_replaceable(
                tx,
                &id,
                procedure,
                home,
                &format!(
                    "superseded before delivery by {}",
                    newest.as_ref().map(|r| r.0.as_str()).unwrap_or("unknown")
                ),
            )?;
        }
    }
    Ok(())
}

/// Ends a replaceable activation before delivery: it, its pending input and
/// its delivery become superseded, with `failure` saying why.
pub(crate) fn end_replaceable(
    tx: &instrukt_core::state_db::rusqlite::Transaction<'_>,
    event: &str,
    procedure: &str,
    home: &str,
    failure: &str,
) -> Result<(), StateError> {
    let path = state::db_path(tx);
    tx.execute("UPDATE procedure_activations SET state='superseded',failure=?4 WHERE event_id=?1 AND procedure=?2 AND exact_home=?3",params![event,procedure,home,failure]).map_err(state::sql(&path))?;
    tx.execute("UPDATE runtime_inputs SET state='superseded' WHERE state='pending' AND input_id IN (SELECT input_id FROM standing_deliveries WHERE event_id=?1 AND procedure=?2 AND exact_home=?3)",params![event,procedure,home]).map_err(state::sql(&path))?;
    tx.execute("UPDATE standing_deliveries SET state='superseded' WHERE event_id=?1 AND procedure=?2 AND exact_home=?3",params![event,procedure,home]).map_err(state::sql(&path))?;
    Ok(())
}

/// Whether `admitted` permits event activation for `event_home`: machine-level
/// event responses must be admitted, and a project-homed event must not belong
/// to a project whose events were withheld (for instance by `NoCompanyIdentity`).
fn events_admitted_for(admitted: &Admitted, event_home: &EventHome) -> bool {
    if !admitted.events_admitted() {
        return false;
    }
    if let EventHome::Project(project) = event_home {
        return !admitted
            .projects()
            .iter()
            .any(|admitted| &admitted.slug == project && !admitted.events);
    }
    true
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::consumer;
    use crate::events::EventEnvelope;
    use crate::state::{self, RunnerState, StateError};
    use instrukt_core::config::{
        Admitted, Current, GLOBAL_SCHEMA_VERSION, PROJECT_SCHEMA_VERSION, serve,
    };
    use instrukt_core::home::Home;
    use instrukt_core::state_db::rusqlite::params;
    use serde_json::json;

    static SERVED_LOCK: Mutex<()> = Mutex::new(());

    fn sample_event(id: &str, home: &str) -> EventEnvelope {
        let payload = json!({
            "id": id,
            "type": "example.changed",
            "source": "test",
            "subject": "project:demo",
            "time": "2026-12-06T12:00:00Z",
            "data": {},
            "home": home,
            "home_owner": "unresolved",
            "related": []
        });
        EventEnvelope::decode(&payload.to_string()).unwrap()
    }

    fn seed_event(state: &RunnerState, seq: i64, event: &EventEnvelope) {
        let encoded = event.encode().unwrap();
        state
            .write::<_, StateError>(|tx| {
                let path = state::db_path(tx);
                tx.execute(
                    "INSERT INTO events (seq, id, name, project, payload, envelope, idempotency_key, logged_at, publication_scope, publication_state) VALUES (?1, ?2, ?3, 'demo', '{}', ?4, ?2, '2026-12-06T12:00:00Z', 'local', 'pending')",
                    params![seq, event.id, event.event_type, encoded],
                )
                .map_err(state::sql(&path))?;
                Ok(())
            })
            .unwrap();
    }

    fn seed_subscription(home: &Home, project: &str) {
        let path = home.index_file();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let yaml = format!(
            "schema_version: 4\nsnippets:\n  - id: acme/procedure/respond\n    description: Respond\n    type: procedure\n    scope: global\n    domain: acme\n    path: domain/acme/procedure/respond.md\n    source_project: {project}\n    role: responder\n    subscriptions: ['example.*']\n    subscription_home: project\n"
        );
        std::fs::write(&path, yaml).unwrap();
    }

    #[test]
    fn unknown_origin_needs_no_subscription_index_to_be_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let index = home.index_file();
        std::fs::create_dir_all(index.parent().unwrap()).unwrap();
        std::fs::write(index, "invalid: [").unwrap();
        let state = RunnerState::new(&home);
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let consumer = consumer(&home, &state, tx).unwrap();
        let now = "2026-12-06T12:00:01Z".parse().unwrap();
        let result = (consumer.reaction)(&sample_event("unknown", "unknown"), now).unwrap();
        assert_eq!(result["activations"], json!(0));
        assert!(matches!(
            rx.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ));
    }

    #[test]
    fn activation_uses_served_generation_even_after_disk_config_changes_or_breaks() {
        let _guard = SERVED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::history::install_test_runtime();
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.root()).unwrap();
        std::fs::write(
            home.global_config(),
            format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\nnats:\n  local: {{url: 'nats://127.0.0.1:4222'}}\n"
            ),
        )
        .unwrap();
        seed_subscription(&home, "demo");
        let candidate = Admitted::load(&home).unwrap();
        assert!(candidate.generation.events_admitted());
        let current = Current::new(candidate.generation);
        serve(&home, &current);

        // Corrupt global config on disk after serving: activation must continue
        // consuming the served generation rather than reading disk or failing.
        std::fs::write(home.global_config(), "schema_version: [\n").unwrap();

        let state = RunnerState::new(&home);
        let event = sample_event("evt-1", "project:demo");
        seed_event(&state, 1, &event);
        let (tx, _rx) = tokio::sync::mpsc::channel(4);
        let consumer = consumer(&home, &state, tx).unwrap();
        let now: jiff::Timestamp = "2026-12-06T12:00:01Z".parse().unwrap();
        let result = (consumer.reaction)(&event, now).unwrap();
        assert_eq!(result["activations"], json!(1));
    }

    #[test]
    fn activation_withholds_project_whose_served_events_are_false() {
        let _guard = SERVED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::history::install_test_runtime();
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.publication_state_dir()).unwrap();
        std::fs::write(
            home.global_config(),
            format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\nnats:\n  local: {{url: 'nats://127.0.0.1:4222'}}\n"
            ),
        )
        .unwrap();

        // Seed a published company repository missing its company identity so
        // admission withholds events for `demo` alone (`NoCompanyIdentity`).
        let checkout = dir.path().join("demo");
        std::fs::create_dir_all(&checkout).unwrap();
        std::fs::write(
            checkout.join(instrukt_core::config::CONFIG_FILE_NAME),
            format!(
                "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\ncompany_repository: true\nmodules: {{todos: false}}\n"
            ),
        )
        .unwrap();
        instrukt_core::git::run(&checkout, ["init", "--quiet", "--initial-branch=main"]).unwrap();
        instrukt_core::git::run(&checkout, ["config", "user.email", "test@example.com"]).unwrap();
        instrukt_core::git::run(&checkout, ["config", "user.name", "Test"]).unwrap();
        instrukt_core::git::run(&checkout, ["add", instrukt_core::config::CONFIG_FILE_NAME])
            .unwrap();
        instrukt_core::git::run(&checkout, ["commit", "--quiet", "-m", "init demo"]).unwrap();
        std::fs::write(
            home.publication_state_dir().join("demo.yaml"),
            format!(
                "project: demo\ncommit: {}\ncheckout: {}\n",
                "a".repeat(40),
                checkout.display()
            ),
        )
        .unwrap();
        seed_subscription(&home, "demo");

        let candidate = Admitted::load(&home).unwrap();
        assert!(candidate.generation.events_admitted());
        let demo = candidate
            .generation
            .projects()
            .iter()
            .find(|project| project.slug.as_str() == "demo")
            .unwrap_or_else(|| panic!("demo missing; findings = {:?}", candidate.findings));
        assert!(!demo.events);
        let current = Current::new(candidate.generation);
        serve(&home, &current);

        let state = RunnerState::new(&home);
        let withheld_event = sample_event("evt-withheld", "project:demo");
        let admitted_event = sample_event("evt-admitted", "project:other");
        seed_event(&state, 1, &withheld_event);
        seed_event(&state, 2, &admitted_event);
        let (tx, _rx) = tokio::sync::mpsc::channel(4);
        let consumer = consumer(&home, &state, tx).unwrap();
        let now: jiff::Timestamp = "2026-12-06T12:00:01Z".parse().unwrap();
        let withheld = (consumer.reaction)(&withheld_event, now).unwrap();
        assert_eq!(withheld["activations"], json!(0));
        let admitted = (consumer.reaction)(&admitted_event, now).unwrap();
        assert_eq!(admitted["activations"], json!(1));
    }

    #[test]
    fn activation_propagates_admission_error_when_unserved_config_is_invalid() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.root()).unwrap();
        std::fs::write(home.global_config(), "schema_version: [\n").unwrap();
        seed_subscription(&home, "demo");

        let state = RunnerState::new(&home);
        let event = sample_event("evt-invalid", "project:demo");
        seed_event(&state, 1, &event);
        let (tx, _rx) = tokio::sync::mpsc::channel(4);
        let consumer = consumer(&home, &state, tx).unwrap();
        let now: jiff::Timestamp = "2026-12-06T12:00:01Z".parse().unwrap();
        let _err = (consumer.reaction)(&event, now).unwrap_err();
    }

    fn assert_excluded_before_index_read(
        event_type: &str,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let home = Home::at_user_home(dir.path().to_path_buf());
        // Corrupt the subscription index so any attempt to read subscriptions fails;
        // excluded disk-headroom transitions must return 0 before reading the index.
        let index = home.index_file();
        if let Some(parent) = index.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&index, "invalid: [")?;
        let state = RunnerState::new(&home);
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        let consumer = consumer(&home, &state, tx)?;
        let now: jiff::Timestamp = "2026-12-06T12:00:01Z".parse()?;

        let envelope = EventEnvelope::decode(
            &json!({
                "id": format!("occ-{event_type}"),
                "type": event_type,
                "source": "computer-1",
                "subject": "install:computer-1/instrukt",
                "time": "2026-12-06T12:00:00Z",
                "data": {},
                "home": "none",
                "home_owner": "none",
                "related": []
            })
            .to_string(),
        )?;
        let result = (consumer.reaction)(&envelope, now)?;
        assert_eq!(result["activations"], json!(0));
        assert!(matches!(
            rx.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ));
        Ok(())
    }

    #[test]
    fn disk_headroom_stalled_is_excluded_before_reading_subscriptions()
    -> Result<(), Box<dyn std::error::Error>> {
        assert_excluded_before_index_read(
            crate::maintenance::UpkeepArea::DiskHeadroom.stalled_type(),
        )
    }

    #[test]
    fn disk_headroom_recovered_is_excluded_before_reading_subscriptions()
    -> Result<(), Box<dyn std::error::Error>> {
        assert_excluded_before_index_read(
            crate::maintenance::UpkeepArea::DiskHeadroom.recovered_type(),
        )
    }
}
