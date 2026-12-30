//! One generic matcher accepts durable responsibilities. Runtime delivery is separate.

use std::collections::BTreeSet;
use std::sync::Arc;

use instrukt_core::config::Admitted;
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, RoleName, SnippetId};
use instrukt_core::index::{DroppedEntry, GlobalIndex, IndexEntries, IndexEntry, IndexScope};
use instrukt_core::publication::PublishedRecord;
use instrukt_core::state_db::rusqlite::params;
use instrukt_core::subscription::{SubscriptionAttendance, SubscriptionHome, SubscriptionIdentity};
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

fn load_index_entries(home: &Home) -> Result<IndexEntries, ReactionError> {
    let index = GlobalIndex::load_entries(home).map_err(|error| {
        tracing::warn!(event = "subscriptions_cleared", error = %error, "publication index unreadable; active subscriptions cleared");
        failure(&error)
    })?;
    match index {
        Some(index) => Ok(index),
        None if PublishedRecord::load_all(home)
            .map_err(|error| failure(&error))?
            .is_empty() =>
        {
            Ok(IndexEntries::default())
        }
        None => {
            tracing::warn!(
                event = "subscriptions_cleared",
                "publication index absent; active subscriptions cleared"
            );
            Err(failure(
                &"publication index absent; active subscriptions cleared",
            ))
        }
    }
}

fn select_frontmatter_subscriptions(index: IndexEntries) -> Subscriptions {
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
    Subscriptions { selected, dropped }
}

/// Reload per event rather than retaining a cache: an unreadable generation can
/// never leave a stale set in memory. An entry that cannot be decoded, or that
/// is no valid subscription, is dropped and named; every other one stays
/// active. An index that cannot be read as a whole is a failure, never empty.
pub(crate) fn subscriptions(home: &Home) -> Result<Subscriptions, ReactionError> {
    Ok(select_frontmatter_subscriptions(load_index_entries(home)?))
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
            if event.event_type == crate::events::CompanyProcedureDue::EVENT_TYPE {
                return activate_scheduled_company_procedure(&home, &state, &wakeup, event, now);
            }
            let index = load_index_entries(&home)?;
            let all_entries = index.entries.clone();
            let subscriptions = select_frontmatter_subscriptions(index).selected;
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
            let mut failed_activations = 0;
            let mut changed = false;
            let mut failed = None;
            let mut handled_company_procedures: BTreeSet<SnippetId> = BTreeSet::new();

            // Company-configured `procedures.<key>.subscriptions` entries apply
            // strictly to events whose origin is that company's own `company:<name>`.
            // Evaluated before global frontmatter subscriptions so an explicit
            // company configuration takes deterministic precedence on conflict.
            if let EventHome::Company(company) = &event.home
                && let Some(admitted_company) =
                    admitted.companies().iter().find(|c| &c.name == company)
            {
                let exact_home = format!("company:{company}");
                for entry in admitted_company
                    .procedures
                    .iter()
                    .filter(|entry| entry.enabled && !entry.subscriptions.is_empty())
                {
                    let matched = entry.subscriptions.iter().any(|raw| {
                        TypePattern::parse(raw)
                            .is_ok_and(|pattern| pattern.matches(&event.event_type))
                    });
                    if !matched {
                        continue;
                    }
                    if !handled_company_procedures.insert(entry.procedure.clone()) {
                        continue;
                    }
                    match resolve_company_procedure_entry(
                        company,
                        &entry.procedure,
                        &all_entries,
                        "company-subscribed procedure",
                    ) {
                        Ok(published) => {
                            let declaration = company_configured_declaration(
                                published,
                                entry.role.as_ref(),
                                entry.identity,
                            );
                            match accept_activation(
                                &state,
                                event,
                                &declaration,
                                &exact_home,
                                &envelope,
                                now,
                            ) {
                                Ok(created) => {
                                    accepted += 1;
                                    changed |= created;
                                }
                                Err(error) => {
                                    tracing::warn!(
                                        event = "activation_acceptance_failed",
                                        procedure = %declaration.id,
                                        home = %exact_home,
                                        error = %error,
                                    );
                                    failed = Some(failure(&error));
                                }
                            }
                        }
                        Err(reason) => {
                            tracing::warn!(
                                event = "company_procedure_activation_failed",
                                procedure = %entry.procedure,
                                home = %exact_home,
                                reason = %reason,
                            );
                            match record_failed_company_activation(
                                &state,
                                event,
                                &entry.procedure,
                                &exact_home,
                                &envelope,
                                &reason,
                                now,
                            ) {
                                Ok(()) => failed_activations += 1,
                                Err(error) => {
                                    tracing::warn!(
                                        event = "activation_acceptance_failed",
                                        procedure = %entry.procedure,
                                        home = %exact_home,
                                        error = %error,
                                    );
                                    failed = Some(failure(&error));
                                }
                            }
                        }
                    }
                }
            }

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
                if handled_company_procedures.contains(&procedure.id) {
                    continue;
                }
                // Each keyed acceptance is independently durable. One failure must
                // not suppress another responsibility, and retries reuse prior keys.
                match accept_activation(&state, event, procedure, &exact_home, &envelope, now) {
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
                None if failed_activations > 0 => {
                    Ok(json!({"activations": accepted, "failed": failed_activations}))
                }
                None => Ok(json!({"activations": accepted})),
            }
        }),
    })
}

fn delivery_kind_for(
    path: &std::path::Path,
    event: &crate::events::EventEnvelope,
) -> Result<instrukt_core::event_type::DeliveryKind, StateError> {
    let catalog = crate::events::EventCatalog::builtin().map_err(|e| state::invalid(path, e))?;
    Ok(catalog
        .get(&event.event_type)
        .map(|d| d.delivery_kind)
        .unwrap_or_else(|| {
            if event
                .extensions
                .get("inbound_delivery")
                .and_then(serde_json::Value::as_str)
                == Some("state")
            {
                instrukt_core::event_type::DeliveryKind::State
            } else {
                instrukt_core::event_type::DeliveryKind::Occurrence
            }
        }))
}

fn accept_activation(
    state: &RunnerState,
    event: &crate::events::EventEnvelope,
    procedure: &IndexEntry,
    exact_home: &str,
    envelope: &str,
    now: jiff::Timestamp,
) -> Result<bool, StateError> {
    state.write(|tx| {
        let path = state::db_path(tx);
        let declaration =
            serde_json::to_string(procedure).map_err(|error| state::invalid(&path, error))?;
        let kind = delivery_kind_for(&path, event)?;
        let kind_str = if kind == instrukt_core::event_type::DeliveryKind::State {
            "state"
        } else {
            "occurrence"
        };
        let inserted = tx
            .execute(
                "INSERT INTO procedure_activations (event_id, procedure, exact_home, envelope, declaration, accepted_at, state, delivery_kind, subject, event_type) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'accepted', ?7, ?8, ?9) ON CONFLICT(event_id, procedure, exact_home) DO NOTHING",
                params![
                    event.id,
                    procedure.id.as_str(),
                    exact_home,
                    envelope,
                    declaration,
                    now.to_string(),
                    kind_str,
                    event.subject.to_string(),
                    event.event_type,
                ],
            )
            .map_err(state::sql(&path))?;
        if kind == instrukt_core::event_type::DeliveryKind::State {
            supersede(tx, event, procedure.id.as_str(), exact_home)?;
        }
        Ok(inserted > 0)
    })
}

fn record_failed_company_activation(
    state: &RunnerState,
    event: &crate::events::EventEnvelope,
    procedure: &SnippetId,
    exact_home: &str,
    envelope: &str,
    reason: &str,
    now: jiff::Timestamp,
) -> Result<(), StateError> {
    state.write(|tx| {
        let path = state::db_path(tx);
        let kind = delivery_kind_for(&path, event)?;
        let kind_str = if kind == instrukt_core::event_type::DeliveryKind::State {
            "state"
        } else {
            "occurrence"
        };
        tx.execute(
            "INSERT INTO procedure_activations (event_id, procedure, exact_home, envelope, declaration, accepted_at, state, failure, delivery_kind, subject, event_type)
             VALUES (?1, ?2, ?3, ?4, '{}', ?5, 'failed', ?6, ?7, ?8, ?9)
             ON CONFLICT(event_id, procedure, exact_home) DO UPDATE
             SET state = 'failed', failure = excluded.failure
             WHERE procedure_activations.state = 'failed'",
            params![
                event.id,
                procedure.as_str(),
                exact_home,
                envelope,
                now.to_string(),
                reason,
                kind_str,
                event.subject.to_string(),
                event.event_type,
            ],
        )
        .map_err(state::sql(&path))?;
        Ok(())
    })
}

fn resolve_company_procedure_entry<'a>(
    company: &ProjectSlug,
    procedure: &SnippetId,
    entries: &'a [IndexEntry],
    label: &str,
) -> Result<&'a IndexEntry, String> {
    let exact_home = format!("company:{company}");
    if procedure.taxonomy() != Some("procedure") {
        return Err(format!("`{procedure}` is not a procedure snippet ID"));
    }
    if procedure.domain().as_ref().map(|d| d.as_str()) == Some("system") {
        return Err(format!(
            "system procedure `{procedure}` cannot be configured for `{exact_home}`"
        ));
    }
    if let Some(slug) = procedure.project_slug()
        && instrukt_core::config::company_key_from_repository(&slug).as_ref() != Some(company)
    {
        return Err(format!(
            "procedure `{procedure}` belongs to project `{slug}`, outside `{exact_home}`"
        ));
    }
    let Some(entry) = entries
        .iter()
        .find(|entry| &entry.id == procedure && entry.taxonomy == "procedure")
    else {
        return Err(format!(
            "{label} `{procedure}` is absent from the published documentation index"
        ));
    };
    if !entry.delivered_by.is_empty() {
        return Err(format!(
            "{label} `{procedure}` is pending-only and not yet delivered"
        ));
    }
    let in_reach = match entry.scope {
        IndexScope::Global => entry.domain != "system",
        IndexScope::Local => {
            instrukt_core::config::company_key_from_repository(&entry.source_project).as_ref()
                == Some(company)
        }
    };
    if !in_reach {
        return Err(format!(
            "{label} `{procedure}` is outside `{exact_home}` reach"
        ));
    }
    if entry.jail.is_some() {
        return Err(format!(
            "{label} `{procedure}` declares jailed execution and cannot activate on the general runtime"
        ));
    }
    Ok(entry)
}

fn company_configured_declaration(
    published: &IndexEntry,
    configured_role: Option<&RoleName>,
    configured_identity: SubscriptionIdentity,
) -> IndexEntry {
    let mut declaration = published.clone();
    declaration.subscription_home = Some(SubscriptionHome::Company);
    declaration.subscription_identity = configured_identity;
    declaration.subscription_attendance = SubscriptionAttendance::Unattended;
    declaration.interruptible = false;
    declaration.role = Some(
        configured_role
            .map(|r| r.as_str().to_owned())
            .or_else(|| declaration.role.take())
            .unwrap_or_else(|| "event-handler".to_owned()),
    );
    declaration
}

/// Exclusively routes a `runner.company_procedure_due` state event to the
/// named delivered published procedure for `company:<name>`, never activating
/// subscribed procedures (including `*` wildcards). Missing, pending-only, or
/// out-of-reach procedures record a visible failed activation without
/// substituting another procedure or home.
fn activate_scheduled_company_procedure(
    home: &Home,
    state: &RunnerState,
    wakeup: &tokio::sync::mpsc::Sender<()>,
    event: &crate::events::EventEnvelope,
    now: jiff::Timestamp,
) -> Result<serde_json::Value, ReactionError> {
    let admitted = match instrukt_core::config::served(home) {
        Some(admitted) => admitted,
        None => Arc::new(
            Admitted::load(home)
                .map_err(|error| failure(&error))?
                .generation,
        ),
    };
    if !events_admitted_for(&admitted, &event.home) {
        return Ok(json!({"activations": 0}));
    }
    let EventHome::Company(company) = &event.home else {
        return Ok(json!({"activations": 0}));
    };
    let exact_home = format!("company:{company}");
    let due: crate::events::CompanyProcedureDue =
        serde_json::from_value(serde_json::Value::Object(event.data.clone()))
            .map_err(|error| failure(&error))?;
    let envelope = event.encode().map_err(|error| failure(&error))?;

    let record_failure = |reason: String| -> Result<serde_json::Value, ReactionError> {
        tracing::warn!(
            event = "scheduled_procedure_activation_failed",
            procedure = %due.procedure,
            home = %exact_home,
            reason = %reason,
        );
        record_failed_company_activation(
            state,
            event,
            &due.procedure,
            &exact_home,
            &envelope,
            &reason,
            now,
        )
        .map_err(|error| failure(&error))?;
        Ok(json!({"activations": 0, "failed": 1}))
    };

    if &due.company != company {
        return record_failure(format!(
            "scheduled event company `{}` does not match event origin `{exact_home}`",
            due.company
        ));
    }

    let index = GlobalIndex::load_entries(home).map_err(|error| failure(&error))?;
    let Some(entries) = index else {
        return record_failure(format!(
            "scheduled procedure `{}` cannot activate because no documentation index is published",
            due.procedure
        ));
    };
    let entry = match resolve_company_procedure_entry(
        company,
        &due.procedure,
        &entries.entries,
        "scheduled procedure",
    ) {
        Ok(entry) => entry,
        Err(reason) => return record_failure(reason),
    };

    let declaration =
        company_configured_declaration(entry, due.role.as_ref(), SubscriptionIdentity::Home);
    let created = accept_activation(state, event, &declaration, &exact_home, &envelope, now)
        .map_err(|error| failure(&error))?;

    if created {
        match wakeup.try_send(()) {
            Ok(()) | Err(tokio::sync::mpsc::error::TrySendError::Full(())) => {}
            Err(tokio::sync::mpsc::error::TrySendError::Closed(())) => tracing::debug!(
                event = "activation_coordinator_stopped",
                "accepted activations remain durable for the next invocation"
            ),
        }
    }
    Ok(json!({"activations": 1}))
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
        let checkout = instrukt_test_support::repo::TestRepo::new().unwrap();
        std::fs::write(
            checkout.path().join(instrukt_core::config::CONFIG_FILE_NAME),
            format!(
                "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\ncompany_repository: true\nmodules: {{todos: false}}\n"
            ),
        )
        .unwrap();
        checkout.commit("init demo").unwrap();
        std::fs::write(
            home.publication_state_dir().join("demo.yaml"),
            format!(
                "project: demo\ncommit: {}\ncheckout: {}\n",
                "a".repeat(40),
                checkout.path().display()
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

    #[test]
    fn scheduled_company_procedure_supersedes_per_entry_resolves_role_and_records_missing_failures()
    -> Result<(), Box<dyn std::error::Error>> {
        let _guard = SERVED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::history::install_test_runtime();
        let dir = tempfile::tempdir()?;
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.root())?;
        std::fs::write(
            home.global_config(),
            format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\nnats:\n  local: {{url: 'nats://127.0.0.1:4222'}}\n"
            ),
        )?;
        let candidate = Admitted::load(&home)?;
        let current = Current::new(candidate.generation);
        serve(&home, &current);

        // Publish: a plain domain procedure (no role), a role-declaring domain procedure,
        // a pending-only domain procedure, and a wildcard `*` company subscriber.
        let index_path = home.index_file();
        std::fs::create_dir_all(index_path.parent().unwrap())?;
        std::fs::write(
            &index_path,
            "schema_version: 4\nsnippets:\n\
             - id: erpnext/procedure/digest\n  description: Digest\n  type: procedure\n  scope: global\n  domain: erpnext\n  path: domain/erpnext/procedure/digest.md\n  source_project: erpnext-ops\n\
             - id: erpnext/procedure/audit\n  description: Audit\n  type: procedure\n  scope: global\n  domain: erpnext\n  path: domain/erpnext/procedure/audit.md\n  source_project: erpnext-ops\n  role: finance-auditor\n\
             - id: erpnext/procedure/pending-only\n  description: Pending\n  type: procedure\n  scope: global\n  domain: erpnext\n  path: domain/erpnext/procedure/pending-only.md\n  source_project: erpnext-ops\n  delivered_by: [future-todo]\n\
             - id: reactions/procedure/wildcard\n  description: Wildcard\n  type: procedure\n  scope: global\n  domain: reactions\n  path: domain/reactions/procedure/wildcard.md\n  source_project: demo\n  role: event-handler\n  subscriptions: ['*']\n  subscription_home: company\n",
        )?;

        let state = RunnerState::new(&home);
        let (tx, _rx) = tokio::sync::mpsc::channel(16);
        let consumer = consumer(&home, &state, tx)?;
        let emit = |entry_key: &str, procedure: &str, role: Option<&str>, time: &str| {
            let fact = crate::events::CompanyProcedureDue {
                company: instrukt_core::ids::ProjectSlug::parse("acme").unwrap(),
                entry_key: instrukt_core::ids::ProjectSlug::parse(entry_key).unwrap(),
                procedure: instrukt_core::ids::SnippetId::parse(procedure).unwrap(),
                role: role.map(|r| instrukt_core::ids::RoleName::parse(r).unwrap()),
                occurrence: time.parse().unwrap(),
                timezone: "UTC".into(),
                local_time: time.into(),
                catch_up: false,
            };
            fact.envelope(&crate::events::EmissionContext {
                source: "computer-1".into(),
                time: time.parse().unwrap(),
                project_owner: crate::events::EventHomeOwner::Company(
                    instrukt_core::ids::ProjectSlug::parse("acme").unwrap(),
                ),
                caller_session: None,
            })
            .unwrap()
        };

        // 1. Two firings of `daily` supersede the older unselected activation, while a
        //    separate `weekly` entry targeting the same procedure is NOT superseded.
        let d1 = emit(
            "daily",
            "erpnext/procedure/digest",
            None,
            "2030-01-05T09:00:00Z",
        );
        let w1 = emit(
            "weekly",
            "erpnext/procedure/digest",
            None,
            "2030-01-05T09:00:00Z",
        );
        let d2 = emit(
            "daily",
            "erpnext/procedure/digest",
            None,
            "2030-01-06T09:00:00Z",
        );
        // 2. Role precedence: omitted entry role keeps procedure's declared role (`finance-auditor`),
        //    explicit entry role overrides it (`custom-role`).
        let a_proc_role = emit(
            "audit-default",
            "erpnext/procedure/audit",
            None,
            "2030-01-05T10:00:00Z",
        );
        let a_entry_role = emit(
            "audit-override",
            "erpnext/procedure/audit",
            Some("custom-role"),
            "2030-01-05T10:00:00Z",
        );
        // 3. Missing and pending-only procedures record visible failed activations.
        let missing = emit(
            "missing-entry",
            "erpnext/procedure/missing",
            None,
            "2030-01-05T11:00:00Z",
        );
        let pending_only = emit(
            "pending-entry",
            "erpnext/procedure/pending-only",
            None,
            "2030-01-05T11:00:00Z",
        );

        for (seq, ev) in [
            &d1,
            &w1,
            &d2,
            &a_proc_role,
            &a_entry_role,
            &missing,
            &pending_only,
        ]
        .into_iter()
        .enumerate()
        {
            seed_event(&state, (seq + 1) as i64, ev);
            (consumer.reaction)(ev, ev.time.timestamp())?;
        }

        struct ActivationRow {
            event_id: String,
            procedure: String,
            state: String,
            failure: Option<String>,
            role: Option<String>,
        }
        let rows: Vec<ActivationRow> = state
            .read(|conn, path| {
                let mut q = conn
                    .prepare(
                        "SELECT event_id, procedure, state, failure, json_extract(declaration, '$.role')
                         FROM procedure_activations ORDER BY rowid",
                    )
                    .map_err(state::sql(path))?;
                q.query_map([], |r| {
                    Ok(ActivationRow {
                        event_id: r.get(0)?,
                        procedure: r.get(1)?,
                        state: r.get(2)?,
                        failure: r.get(3)?,
                        role: r.get(4)?,
                    })
                })
                .map_err(state::sql(path))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(state::sql(path))
            })?
            .unwrap_or_default();

        // Wildcard subscriber never matched.
        assert!(
            !rows
                .iter()
                .any(|row| row.procedure == "reactions/procedure/wildcard")
        );

        let row_of = |ev: &EventEnvelope| rows.iter().find(|row| row.event_id == ev.id).unwrap();
        assert_eq!(row_of(&d1).state, "superseded");
        assert_eq!(row_of(&w1).state, "accepted");
        assert_eq!(row_of(&d2).state, "accepted");
        assert_eq!(row_of(&d2).role.as_deref(), Some("event-handler"));
        assert_eq!(
            row_of(&a_proc_role).role.as_deref(),
            Some("finance-auditor")
        );
        assert_eq!(row_of(&a_entry_role).role.as_deref(), Some("custom-role"));
        assert_eq!(row_of(&missing).state, "failed");
        assert!(
            row_of(&missing)
                .failure
                .as_deref()
                .is_some_and(|f| f.contains("absent"))
        );
        assert_eq!(row_of(&pending_only).state, "failed");
        assert!(
            row_of(&pending_only)
                .failure
                .as_deref()
                .is_some_and(|f| f.contains("pending-only"))
        );

        Ok(())
    }
}
