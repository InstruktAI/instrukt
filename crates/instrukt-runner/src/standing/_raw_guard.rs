//! Standing-delivery guard withholding raw GitHub events for projects that
//! declare `github.contribution_bar` (`project/instrukt/spec/feature/runner/outside-contributions`).

use instrukt_core::config::{
    Admitted, RawRouteReadiness, event_type_in_domains, raw_route_readiness_for_entries,
};
use instrukt_core::ids::ProjectSlug;
use instrukt_core::index::IndexEntry;
use instrukt_core::state_db::rusqlite::params;

use crate::events::{EventEnvelope, EventHome};
use crate::state::{self, RunnerState, StateError};

pub(super) const RAW_CONTRIBUTION_WITHHELD: &str =
    "raw GitHub event withheld from session delivery while outside contributions are declared";

fn parse_exact_home(home: &str) -> EventHome {
    if home == "platform" {
        return EventHome::None;
    }
    if let Some(project) = home.strip_prefix("project:")
        && let Ok(slug) = ProjectSlug::parse(project)
    {
        return EventHome::Project(slug);
    }
    if let Some(company) = home.strip_prefix("company:")
        && let Ok(slug) = ProjectSlug::parse(company)
    {
        return EventHome::Company(slug);
    }
    if let Some(person) = home.strip_prefix("person:")
        && let Ok(slug) = ProjectSlug::parse(person)
    {
        return EventHome::Person(slug);
    }
    EventHome::Unknown
}

pub(super) fn is_blocked(
    admitted: &Admitted,
    exact_home: &str,
    envelope: &str,
    declaration: &IndexEntry,
) -> bool {
    let any_declared = admitted
        .projects()
        .iter()
        .any(|project| project.contributions.is_declared());
    if !any_declared {
        return false;
    }
    let Ok(event) = EventEnvelope::decode(envelope) else {
        return true;
    };
    let home = parse_exact_home(exact_home);
    if crate::consumers::raw_contribution_route_blocks(admitted, &event, Some(&home)) {
        return true;
    }
    if let EventHome::Project(slug) = &home
        && let Some(project) = admitted
            .projects()
            .iter()
            .find(|project| &project.slug == slug && project.contributions.is_declared())
    {
        let Ok(domains) = project.config.github_webhook_domains() else {
            return true;
        };
        if !domains.is_empty() && event_type_in_domains(&event.event_type, &domains) {
            return !matches!(
                raw_route_readiness_for_entries(
                    &domains,
                    Some(slug),
                    std::slice::from_ref(declaration),
                    &[],
                ),
                RawRouteReadiness::Ready
            );
        }
    }
    false
}

pub(super) fn withhold(
    state: &RunnerState,
    responsibility: &str,
    event_id: &str,
    procedure: &str,
    exact_home: &str,
) -> Result<(), StateError> {
    state.write::<_, StateError>(|tx| {
        let path = state::db_path(tx);
        let on_sql = state::sql(&path);
        let captured_in_unstarted: bool = tx
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM standing_deliveries d
                    JOIN procedure_responsibilities r ON r.responsibility = d.responsibility
                    WHERE d.event_id = ?1 AND d.procedure = ?2 AND d.exact_home = ?3
                      AND d.responsibility = ?4 AND d.state = 'selected' AND d.target IS NULL
                      AND r.session IS NULL
                )",
                params![event_id, procedure, exact_home, responsibility],
                |row| row.get(0),
            )
            .map_err(&on_sql)?;
        if captured_in_unstarted {
            let has_binding: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM runtime_bindings WHERE semantic_key = ?1)",
                    params![responsibility],
                    |row| row.get(0),
                )
                .map_err(&on_sql)?;
            if !has_binding {
                tx.execute(
                    "DELETE FROM procedure_responsibilities WHERE responsibility = ?1 AND session IS NULL",
                    params![responsibility],
                )
                .map_err(&on_sql)?;
                tx.execute(
                    "UPDATE standing_deliveries SET state = 'pending', input_id = NULL
                     WHERE responsibility = ?1 AND state = 'selected' AND target IS NULL",
                    params![responsibility],
                )
                .map_err(&on_sql)?;
            }
        }
        tx.execute(
            "UPDATE runtime_inputs SET state = 'superseded', failure = ?4
             WHERE state = 'pending'
               AND input_id IN (
                   SELECT input_id FROM standing_deliveries
                   WHERE event_id = ?1 AND procedure = ?2 AND exact_home = ?3
               )",
            params![event_id, procedure, exact_home, RAW_CONTRIBUTION_WITHHELD],
        )
        .map_err(&on_sql)?;
        tx.execute(
            "UPDATE standing_deliveries SET state = 'pending', failure = ?4, input_id = NULL, target = NULL
             WHERE event_id = ?1 AND procedure = ?2 AND exact_home = ?3
               AND state IN ('pending', 'pending_input', 'selected')",
            params![event_id, procedure, exact_home, RAW_CONTRIBUTION_WITHHELD],
        )
        .map_err(&on_sql)?;
        tx.execute(
            "UPDATE procedure_activations SET state = 'pending', failure = ?4
             WHERE event_id = ?1 AND procedure = ?2 AND exact_home = ?3
               AND state IN ('accepted', 'pending')",
            params![event_id, procedure, exact_home, RAW_CONTRIBUTION_WITHHELD],
        )
        .map_err(&on_sql)?;
        Ok(())
    })
}

pub(super) fn unstarted_opening_blocked(
    state: &RunnerState,
    admitted: &Admitted,
    responsibility: &str,
) -> Result<bool, StateError> {
    if !admitted
        .projects()
        .iter()
        .any(|project| project.contributions.is_declared())
    {
        return Ok(false);
    }
    let rows = state
        .read(|conn, path| {
            let on_sql = state::sql(path);
            let mut query = conn
                .prepare(
                    "SELECT exact_home, envelope, declaration
                     FROM standing_deliveries
                     WHERE responsibility = ?1 AND state = 'selected' AND target IS NULL",
                )
                .map_err(&on_sql)?;
            query
                .query_map([responsibility], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })
                .map_err(&on_sql)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(&on_sql)
        })?
        .unwrap_or_default();
    for (home, envelope, declaration) in rows {
        let Ok(declaration) = serde_json::from_str::<IndexEntry>(&declaration) else {
            return Ok(true);
        };
        if is_blocked(admitted, &home, &envelope, &declaration) {
            return Ok(true);
        }
    }
    Ok(false)
}
