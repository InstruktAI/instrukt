//! Ordered role/profile selection and expiring local capacity marks.
mod _capacity;
mod _exhaustion;
mod _makers;

pub(crate) use _capacity::record as record_capacity;
pub use _capacity::{Exhausted, observe as observe_capacity};
pub(crate) use _exhaustion::Accounts;
pub use _makers::select_native;
pub(crate) use _makers::{commit_makers, makers_last};

const QUOTA_DEFAULT_SECONDS: i64 = 3600;
use instrukt_core::config::{AgentSelection, Configuration};
use instrukt_core::ids::ProfileName;
use serde::{Deserialize, Serialize};

/// The order a session that runs in `exact_home` is started on in place of
/// its role mapping's: a company home's `profiles`, when it names them.
pub fn home_order(
    home: &instrukt_core::home::Home,
    exact_home: &str,
) -> Result<Option<Vec<instrukt_core::ids::ProfileName>>, crate::sessions::SessionsError> {
    let Some(company) = exact_home.strip_prefix("company:") else {
        return Ok(None);
    };
    let company = instrukt_core::ids::ProjectSlug::parse(company)
        .map_err(|e| crate::sessions::SessionsError::Refused(e.to_string()))?;
    Ok(Configuration::load_company(home, &company)?.profiles()?)
}

/// Persisted agent/model marks, normalized at the command's controlled clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AvailabilityStatus {
    Available,
    Unavailable,
    Degraded,
}
impl AvailabilityStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Unavailable => "unavailable",
            Self::Degraded => "degraded",
        }
    }
}
#[derive(Debug, Clone, Serialize)]
pub struct Availability {
    pub profile: ProfileName,
    pub model: Option<String>,
    pub status: AvailabilityStatus,
    pub until: Option<jiff::Timestamp>,
    pub reason: Option<String>,
}

pub fn availability(
    home: &instrukt_core::home::Home,
    now: jiff::Timestamp,
) -> Result<Vec<Availability>, crate::sessions::SessionsError> {
    use crate::state::{self, RunnerState};
    let state = RunnerState::new(home);
    let mut rows = state
        .read(|conn, path| {
            let mut q = conn
                .prepare(
                    "SELECT agent,model,status,status_until,reason
                     FROM agent_availability
                     ORDER BY agent, model, CASE source WHEN 'manual' THEN 0 ELSE 1 END",
                )
                .map_err(state::sql(path))?;
            q.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })
            .map_err(state::sql(path))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(state::sql(path))
        })?
        .unwrap_or_default();
    rows.extend(_capacity::marks(home)?);
    rows.sort_by(|left, right| (&left.0, &left.1).cmp(&(&right.0, &right.1)));
    rows.into_iter()
        .map(|(profile, model, status, until, reason)| {
            let until = until
                .map(|v| v.parse::<jiff::Timestamp>())
                .transpose()
                .map_err(|e| crate::sessions::SessionsError::Refused(e.to_string()))?;
            let status: AvailabilityStatus =
                serde_json::from_value(serde_json::Value::String(status))
                    .map_err(|e| crate::sessions::SessionsError::Refused(e.to_string()))?;
            let expired = until.is_some_and(|until| until <= now);
            Ok(Availability {
                profile: ProfileName::parse(&profile)
                    .map_err(|e| crate::sessions::SessionsError::Refused(e.to_string()))?,
                model: (!model.is_empty()).then_some(model),
                status: if expired {
                    AvailabilityStatus::Available
                } else {
                    status
                },
                until: if expired { None } else { until },
                reason: if expired { None } else { reason },
            })
        })
        .collect()
}

pub fn mark_availability(
    home: &instrukt_core::home::Home,
    mark: &Availability,
    now: jiff::Timestamp,
) -> Result<(), crate::sessions::SessionsError> {
    use crate::state::{self, RunnerState, StateError};
    use instrukt_core::state_db::rusqlite::params;
    let profiles = instrukt_core::config::Agents::load(home)?;
    let Some(profile) = profiles.profiles.get(&mark.profile) else {
        return Err(crate::sessions::SessionsError::Refused(format!(
            "unknown profile `{}`",
            mark.profile
        )));
    };
    if mark.model.as_ref().is_some_and(|m| m.trim().is_empty()) {
        return Err(crate::sessions::SessionsError::Refused(
            "model name must be nonempty".into(),
        ));
    }
    if mark.status == AvailabilityStatus::Available {
        let instance = &profile.instance;
        let runtime = Configuration::load(home, None)?.runner_runtime()?;
        let accounts = Accounts::load(home)?;
        RunnerState::new(home).write::<_, StateError>(|tx| {
            tx.execute(
                "DELETE FROM agent_availability WHERE agent=?1 AND model=?2",
                params![mark.profile.as_str(), mark.model.as_deref().unwrap_or("")],
            )
            .map_err(state::sql(&state::db_path(tx)))?;
            if let Some(model) = &mark.model {
                tx.execute(
                    "UPDATE agent_execution_capacity SET status_until=NULL,reason=NULL
                     WHERE runtime=?1 AND instance=?2 AND model=?3",
                    params![runtime.name, instance.as_str(), model],
                )
                .map_err(state::sql(&state::db_path(tx)))?;
            }
            if let Some(accounts) = &accounts {
                accounts.settle(tx, now)?;
            }
            Ok(())
        })?;
        return Ok(());
    }
    if mark.status != AvailabilityStatus::Available && mark.model.is_some() && mark.until.is_none()
    {
        return Err(crate::sessions::SessionsError::Refused(
            "non-available model status requires --until <RFC3339>".into(),
        ));
    }
    if mark.until.is_some_and(|until| until <= now) {
        return Err(crate::sessions::SessionsError::Refused(
            "availability expiry must be in the future".into(),
        ));
    }
    if mark.status == AvailabilityStatus::Unavailable
        && mark
            .reason
            .as_deref()
            .is_none_or(|reason| reason.trim().is_empty())
    {
        return Err(crate::sessions::SessionsError::Refused(
            "unavailable status requires --reason".into(),
        ));
    }
    RunnerState::new(home).write::<_, StateError>(|tx| {
        tx.execute(
            "INSERT INTO agent_availability(agent,model,source,status,status_until,reason)
             VALUES (?1,?2,'manual',?3,?4,?5)
             ON CONFLICT(agent,model,source) DO UPDATE SET
               status=excluded.status,status_until=excluded.status_until,reason=excluded.reason",
            params![
                mark.profile.as_str(),
                mark.model.as_deref().unwrap_or(""),
                mark.status.as_str(),
                mark.until.map(|v| v.to_string()),
                mark.reason
            ],
        )
        .map_err(state::sql(&state::db_path(tx)))?;
        Ok(())
    })?;
    Ok(())
}

/// Walk the configured sequence once. Native worker commands may have no
/// cached readiness, but still observe all persisted capacity restrictions.
pub fn select(
    home: &instrukt_core::home::Home,
    candidates: &[AgentSelection],
    observed: Option<&crate::runtime::ProviderSnapshot>,
    now: jiff::Timestamp,
) -> Result<AgentSelection, crate::sessions::SessionsError> {
    let marks = availability(home, now)?;
    let restriction = |profile: &ProfileName, model: Option<&str>| {
        marks.iter().find(|mark| {
            mark.profile == *profile
                && mark.model.as_deref() == model
                && mark.status != AvailabilityStatus::Available
        })
    };
    let mut tried = Vec::new();
    for selection in candidates {
        if let Some(mark) = restriction(&selection.profile, None)
            .or_else(|| restriction(&selection.profile, Some(&selection.model)))
        {
            tracing::warn!(event="agent_selection_skip",profile=%selection.profile,model=%selection.model,status=%mark.status.as_str(),until=?mark.until,reason=%mark.reason.as_deref().unwrap_or("local capacity restriction"));
            tried.push(format!("{} / {}", selection.profile, selection.model));
            continue;
        }
        let Some(snapshot) = observed else {
            return Ok(selection.clone());
        };
        let cause = match snapshot
            .providers
            .iter()
            .find(|provider| provider.instance == selection.instance)
        {
            None => Some("instance missing".into()),
            Some(provider) if provider.kind != Some(selection.kind) => {
                Some("instance harness kind differs from configured kind".into())
            }
            Some(provider) if provider.unavailable_reason.is_some() => {
                provider.unavailable_reason.clone()
            }
            Some(provider)
                if !snapshot.native_picks.contains(&selection.model)
                    && !provider.models.iter().any(|model| {
                        model.name == selection.model || model.aliases.contains(&selection.model)
                    }) =>
            {
                Some("model not reported by instance".into())
            }
            Some(_) => None,
        };
        if let Some(cause) = cause {
            tried.push(format!(
                "{} / {}: {cause}",
                selection.profile, selection.model
            ));
            tracing::warn!(event="agent_readiness_skip",profile=%selection.profile,instance=%selection.instance,model=%selection.model,reason=%cause);
            continue;
        }
        return Ok(selection.clone());
    }
    Err(crate::sessions::SessionsError::OrderExhausted { tried })
}

struct ProfileQuota {
    profile: ProfileName,
    exhausted: ExhaustedModels,
}

/// Makes `source='quota'` rows in `agent_availability` match a snapshot for
/// every profile it covers, in one transaction: each exhausted model gets its
/// quota mark, and the profile's other automatic marks are removed. Manual
/// restrictions (`source='manual'`) are never touched. Returns how many
/// events the accounts that changed took.
fn match_quota(
    home: &instrukt_core::home::Home,
    profiles: &[ProfileQuota],
    now: jiff::Timestamp,
) -> Result<usize, crate::sessions::SessionsError> {
    use crate::state::{self, RunnerState, StateError};
    use instrukt_core::state_db::rusqlite::params;
    let mut cleared = Vec::new();
    let accounts = Accounts::load(home)?;
    let events = RunnerState::new(home).write::<_, StateError>(|tx| {
        cleared.clear();
        for quota in profiles {
            let marked = {
                let mut query = tx
                    .prepare("SELECT model FROM agent_availability WHERE agent=?1 AND source='quota'")
                    .map_err(state::sql(&state::db_path(tx)))?;
                query
                    .query_map(params![quota.profile.as_str()], |row| row.get::<_, String>(0))
                    .and_then(Iterator::collect::<Result<Vec<_>, _>>)
                    .map_err(state::sql(&state::db_path(tx)))?
            };
            for model in marked
                .into_iter()
                .filter(|model| !quota.exhausted.contains_key(model))
            {
                tx.execute(
                    "DELETE FROM agent_availability WHERE agent=?1 AND model=?2 AND source='quota'",
                    params![quota.profile.as_str(), model],
                )
                .map_err(state::sql(&state::db_path(tx)))?;
                cleared.push((quota.profile.clone(), model));
            }
            for (model, (until, cause)) in &quota.exhausted {
                tx.execute(
                    "INSERT INTO agent_availability(agent,model,source,status,status_until,reason)
                     VALUES(?1,?2,'quota','unavailable',?3,?4)
                     ON CONFLICT(agent,model,source) DO UPDATE SET
                       status=excluded.status,status_until=excluded.status_until,reason=excluded.reason",
                    params![quota.profile.as_str(), model, until.to_string(), cause],
                )
                .map_err(state::sql(&state::db_path(tx)))?;
            }
        }
        accounts
            .as_ref()
            .map_or(Ok(0), |accounts| accounts.settle(tx, now))
    })?;
    for quota in profiles {
        let mut marks: std::collections::BTreeMap<&(jiff::Timestamp, String), usize> =
            std::collections::BTreeMap::new();
        for key in quota.exhausted.values() {
            *marks.entry(key).or_default() += 1;
        }
        for ((until, cause), models) in marks {
            tracing::warn!(event="agent_quota_marked",profile=%quota.profile,models,until=%until,reason=%cause);
        }
    }
    for (profile, model) in cleared {
        tracing::info!(event = "agent_quota_cleared", profile = %profile, model = %model);
    }
    Ok(events)
}

/// Marks the models of each profile whose provider a snapshot reports at a
/// full usage window, until the window resets, and removes that profile's
/// automatic marks the snapshot no longer supports: once, by the refresh that
/// read the snapshot. A missing reset defaults to one hour after the
/// snapshot was observed, so a snapshot read again never moves the expiry.
/// Returns how many events the accounts that changed took.
pub(crate) fn apply_usage(
    home: &instrukt_core::home::Home,
    observed: &crate::runtime::ObservedSnapshot,
) -> Result<usize, crate::sessions::SessionsError> {
    apply_windows(home, &observed.snapshot, observed.at)
}

/// The family a configured model id names: its second `-`-separated
/// segment, after the provider prefix (`claude-fable-5-1` is `fable`), or
/// the whole id when it has one segment (`opus`), lowercase.
fn model_family(model: &str) -> String {
    let mut segments = model.split('-');
    let first = segments.next().unwrap_or(model);
    segments.next().unwrap_or(first).to_lowercase()
}

/// The models that are out of quota, each until when and why.
type ExhaustedModels = std::collections::BTreeMap<String, (jiff::Timestamp, String)>;

/// Which of `models` the full windows of `usage`, observed at `observed_at`,
/// restrict. Each keeps the latest active reset among the windows that apply
/// to it: a window scoped to a model family applies to that family's models
/// only.
fn exhausted_models(
    usage: &[crate::runtime::UsageWindow],
    models: &std::collections::BTreeSet<&str>,
    observed_at: jiff::Timestamp,
) -> Result<ExhaustedModels, crate::sessions::SessionsError> {
    let mut exhausted = ExhaustedModels::new();
    for window in usage.iter().filter(|window| window.used_percent == 100.0) {
        let (until, defaulted) = match window.resets_at {
            Some(until) => (until, false),
            None => (
                observed_at
                    .checked_add(jiff::SignedDuration::from_secs(QUOTA_DEFAULT_SECONDS))
                    .map_err(|_| {
                        crate::sessions::SessionsError::Refused(
                            "cannot compute quota expiry".into(),
                        )
                    })?,
                true,
            ),
        };
        if until <= observed_at {
            continue;
        }
        let cause = format!(
            "quota: window {} at 100%{}",
            window.id,
            if defaulted {
                "; one-hour default expiry (resetsAt missing)"
            } else {
                ""
            }
        );
        for model in models.iter().copied().filter(|model| {
            window
                .model_family
                .as_deref()
                .is_none_or(|family| model_family(model) == family)
        }) {
            if exhausted
                .get(model)
                .is_none_or(|(latest, _)| until > *latest)
            {
                exhausted.insert(model.to_owned(), (until, cause.clone()));
            }
        }
    }
    Ok(exhausted)
}

/// Matches the automatic quota marks to the full usage windows of
/// `snapshot`, observed at `observed_at`.
fn apply_windows(
    home: &instrukt_core::home::Home,
    snapshot: &crate::runtime::ProviderSnapshot,
    observed_at: jiff::Timestamp,
) -> Result<usize, crate::sessions::SessionsError> {
    let agents = instrukt_core::config::Agents::load(home)?;
    let mut covered = Vec::new();
    for (name, models) in agents.inventory() {
        let profile = &agents.profiles[name];
        let Some(provider) = snapshot
            .providers
            .iter()
            .find(|p| p.instance == profile.instance)
        else {
            continue;
        };
        covered.push(ProfileQuota {
            profile: name.clone(),
            exhausted: exhausted_models(&provider.usage, &models, observed_at)?,
        });
    }
    match_quota(home, &covered, observed_at)
}

/// Resolve an assignment before recording a new native launch. A retained
/// opening without a launch identity can already carry its selected model.
pub(crate) fn prepare_start(
    home: &instrukt_core::home::Home,
    adapter: &dyn crate::runtime::RuntimeAdapter,
    request: &crate::runtime::RuntimeStart,
    now: jiff::Timestamp,
) -> Result<crate::runtime::RuntimeStart, crate::sessions::SessionsError> {
    let mut prepared = request.clone();
    if let Some(candidates) = prepared.candidates.take() {
        prepared.selection = Some(select(
            home,
            &candidates,
            adapter.last_snapshot().as_ref().map(|s| &s.snapshot),
            now,
        )?);
    } else if prepared.selection.is_none() {
        return Err(crate::sessions::SessionsError::Refused(
            "missing role choices for fresh start".into(),
        ));
    }
    prepared.selection_evidence =
        Some(adapter.selection_realization(crate::runtime::SelectionOperation::ThreadStart));
    Ok(prepared)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::UsageWindow;
    use instrukt_core::home::Home;

    const MODELS: [&str; 2] = ["claude-opus-5-5", "claude-fable-5-2"];

    fn window(used_percent: f64, resets_at: Option<&str>, family: Option<&str>) -> UsageWindow {
        UsageWindow {
            id: "weekly".into(),
            used_percent,
            resets_at: resets_at.map(|at| at.parse().unwrap()),
            model_family: family.map(str::to_owned),
        }
    }

    /// What `usage`, read at midnight, restricts, and until when.
    fn restricted(usage: &[UsageWindow]) -> Vec<(String, String)> {
        let midnight = "2030-01-01T00:00:00Z".parse().unwrap();
        exhausted_models(usage, &MODELS.into(), midnight)
            .unwrap()
            .into_iter()
            .map(|(model, (until, _))| (model, until.to_string()))
            .collect()
    }

    fn until(model: &str, at: &str) -> (String, String) {
        (model.to_owned(), at.to_owned())
    }

    #[test]
    fn a_full_window_restricts_every_model_of_the_account_until_it_resets() {
        assert_eq!(
            restricted(&[window(100.0, Some("2030-01-08T00:00:00Z"), None)]),
            [
                until("claude-fable-5-2", "2030-01-08T00:00:00Z"),
                until("claude-opus-5-5", "2030-01-08T00:00:00Z"),
            ]
        );
    }

    #[test]
    fn a_window_with_room_restricts_nothing() {
        assert!(restricted(&[window(99.9, Some("2030-01-08T00:00:00Z"), None)]).is_empty());
    }

    #[test]
    fn a_full_window_of_one_model_family_restricts_that_family_only() {
        assert_eq!(
            restricted(&[window(100.0, Some("2030-01-08T00:00:00Z"), Some("fable"))]),
            [until("claude-fable-5-2", "2030-01-08T00:00:00Z")]
        );
    }

    #[test]
    fn a_full_window_without_a_reset_restricts_for_an_hour_from_its_reading() {
        assert_eq!(
            restricted(&[window(100.0, None, Some("opus"))]),
            [until("claude-opus-5-5", "2030-01-01T01:00:00Z")]
        );
    }

    #[test]
    fn manual_and_quota_marks_coexist_with_manual_precedence_and_available_clears_both() {
        crate::history::install_test_runtime();

        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().join("home"));
        let agents_file = home.agents_file();
        std::fs::create_dir_all(agents_file.parent().unwrap()).unwrap();
        std::fs::write(
            home.global_config(),
            format!(
                "schema_version: {}\ncomputer: test-host\nrunner:\n  runtime: t3\n",
                instrukt_core::config::GLOBAL_SCHEMA_VERSION
            ),
        )
        .unwrap();
        std::fs::write(&agents_file, "schema_version: 5\nroles: {}\n").unwrap();

        let now: jiff::Timestamp = "2030-01-01T00:00:00Z".parse().unwrap();
        let later: jiff::Timestamp = "2030-01-01T02:00:00Z".parse().unwrap();
        let profile = ProfileName::parse("codex").unwrap();

        mark_availability(
            &home,
            &Availability {
                profile: profile.clone(),
                model: Some("gpt-5".into()),
                status: AvailabilityStatus::Degraded,
                until: Some(later),
                reason: Some("manual note".into()),
            },
            now,
        )
        .unwrap();
        let mut exhausted = std::collections::BTreeMap::new();
        exhausted.insert("gpt-5".to_owned(), (later, "quota: 5h at 100%".to_owned()));
        match_quota(
            &home,
            &[ProfileQuota {
                profile: profile.clone(),
                exhausted,
            }],
            now,
        )
        .unwrap();

        // Both manual and quota marks coexist; manual is ordered before quota.
        let marks = availability(&home, now).unwrap();
        assert_eq!(marks.len(), 2);
        assert_eq!(marks[0].status, AvailabilityStatus::Degraded);
        assert_eq!(marks[0].reason.as_deref(), Some("manual note"));
        assert_eq!(marks[1].status, AvailabilityStatus::Unavailable);
        assert_eq!(marks[1].reason.as_deref(), Some("quota: 5h at 100%"));

        // Snapshot refresh touching only source='quota' clears quota without touching manual.
        match_quota(
            &home,
            &[ProfileQuota {
                profile: profile.clone(),
                exhausted: std::collections::BTreeMap::new(),
            }],
            now,
        )
        .unwrap();
        let after_quota_clear = availability(&home, now).unwrap();
        assert_eq!(after_quota_clear.len(), 1);
        assert_eq!(after_quota_clear[0].status, AvailabilityStatus::Degraded);
        assert_eq!(after_quota_clear[0].reason.as_deref(), Some("manual note"));

        // Re-add quota mark, then verify explicit Available clears BOTH sources.
        let mut exhausted = std::collections::BTreeMap::new();
        exhausted.insert("gpt-5".to_owned(), (later, "quota: 5h at 100%".to_owned()));
        match_quota(
            &home,
            &[ProfileQuota {
                profile: profile.clone(),
                exhausted,
            }],
            now,
        )
        .unwrap();
        assert_eq!(availability(&home, now).unwrap().len(), 2);

        mark_availability(
            &home,
            &Availability {
                profile: profile.clone(),
                model: Some("gpt-5".into()),
                status: AvailabilityStatus::Available,
                until: None,
                reason: None,
            },
            now,
        )
        .unwrap();
        assert!(availability(&home, now).unwrap().is_empty());
    }
}
