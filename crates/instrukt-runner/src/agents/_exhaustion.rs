//! Which accounts are out of quota, told as events (`agent-selection`, "An
//! account that runs out"). The automatic marks are the state; the last event
//! of each account says what was told. The two are compared in the
//! transaction that changes a mark, and on each wake-up for a mark that ran
//! out by itself, so nothing is stored for it.
use std::collections::{BTreeMap, BTreeSet};

use instrukt_core::config::{Agents, Configuration};
use instrukt_core::home::Home;
use instrukt_core::ids::{ProfileName, SessionRef};
use instrukt_core::state_db::rusqlite::{Transaction, params};
use jiff::Timestamp;

use crate::event_log::record_local_on;
use crate::events::{
    AgentsExhausted, AgentsRestored, AppendOutcome, EmissionContext, EventEnvelope, EventHomeOwner,
    ExhaustedAccount,
};
use crate::runtime::CapacityOutcome;
use crate::sessions::SessionsError;
use crate::state::{self, StateError};

/// When the quota is available again, and what said it ran out.
type Exhaustion = (Timestamp, String);

/// The configured accounts of this computer, as their events name them.
pub(crate) struct Accounts {
    computer: String,
    runtime: String,
    agents: Agents,
}

impl Accounts {
    /// `None` when this computer has no runtime to run a session on.
    pub fn load(home: &Home) -> Result<Option<Self>, SessionsError> {
        let config = Configuration::load(home, None)?;
        if !config.runner_runtime_configured()? {
            return Ok(None);
        }
        Ok(Some(Self {
            computer: instrukt_core::machine::machine_id(home)
                .map_err(|error| SessionsError::Refused(error.to_string()))?
                .to_string(),
            runtime: config.runner_runtime()?.name.to_owned(),
            agents: Agents::load(home)?,
        }))
    }

    /// Records what changed since the last event of each account; returns how
    /// many events that took.
    pub fn settle(&self, tx: &Transaction<'_>, now: Timestamp) -> Result<usize, StateError> {
        let exhausted = self.exhausted(tx, now)?;
        let told = told(tx, &self.computer)?;
        let context = self.context(now);
        let mut envelopes = Vec::new();
        for account in &told {
            // A model told on its own stays out while its whole account is.
            let covered = exhausted.contains_key(account)
                || exhausted.contains_key(&ExhaustedAccount {
                    model: None,
                    ..account.clone()
                });
            if !covered {
                let restored = AgentsRestored {
                    account: account.clone(),
                };
                envelopes.push(restored.envelope(&context));
            }
        }
        for (account, (resets_at, cause)) in &exhausted {
            if !told.contains(account) {
                let exhausted = AgentsExhausted {
                    account: account.clone(),
                    resets_at: *resets_at,
                    cause: cause.clone(),
                    run: None,
                };
                envelopes.push(exhausted.envelope(&context));
            }
        }
        append(tx, envelopes, now)
    }

    /// Records that a run of `session` ended on a quota that is still out: an
    /// event for each run, because the session that had it is to be continued
    /// even when the account was known to be out. [`Self::settle`] told that
    /// before.
    pub fn run_ended(
        &self,
        tx: &Transaction<'_>,
        session: &SessionRef,
        outcome: &CapacityOutcome,
        now: Timestamp,
    ) -> Result<usize, StateError> {
        let exhausted = self.exhausted(tx, now)?;
        let context = self.context(now);
        let envelopes = exhausted
            .into_iter()
            .filter(|(account, _)| {
                self.agents
                    .profiles
                    .get(&account.profile)
                    .is_some_and(|profile| profile.instance == outcome.instance)
                    && account
                        .model
                        .as_ref()
                        .is_none_or(|model| *model == outcome.model)
            })
            .map(|(account, (resets_at, cause))| {
                AgentsExhausted {
                    account,
                    resets_at,
                    cause,
                    run: Some((session.clone(), outcome.run.clone())),
                }
                .envelope(&context)
            })
            .collect();
        append(tx, envelopes, now)
    }

    fn context(&self, now: Timestamp) -> EmissionContext {
        EmissionContext {
            source: self.computer.clone(),
            time: now,
            project_owner: EventHomeOwner::None,
            caller_session: None,
        }
    }

    /// The accounts out of quota at `now` by the automatic marks: the account
    /// itself once none of the models configured on it is left, its models one
    /// by one before that. A person's own marks are a choice and not counted.
    fn exhausted(
        &self,
        tx: &Transaction<'_>,
        now: Timestamp,
    ) -> Result<BTreeMap<ExhaustedAccount, Exhaustion>, StateError> {
        let path = state::db_path(tx);
        let mut marks: BTreeMap<(String, String), Exhaustion> = BTreeMap::new();
        let mut mark = |profile: String, model: String, until: String, cause: Option<String>| {
            let until: Timestamp = until.parse().map_err(|e| state::invalid(&path, e))?;
            if until > now {
                let cause = cause.unwrap_or_default();
                let kept = marks
                    .entry((profile, model))
                    .or_insert_with(|| (until, cause.clone()));
                if until > kept.0 {
                    *kept = (until, cause);
                }
            }
            Ok::<_, StateError>(())
        };
        let read = |sql: &str, params: &[&dyn instrukt_core::state_db::rusqlite::ToSql]| {
            tx.prepare(sql)
                .and_then(|mut query| {
                    query
                        .query_map(params, |row| {
                            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                        })?
                        .collect::<Result<Vec<(String, String, String, Option<String>)>, _>>()
                })
                .map_err(state::sql(&path))
        };
        for (profile, model, until, cause) in read(
            "SELECT agent,model,status_until,reason FROM agent_availability
             WHERE source='quota' AND status_until IS NOT NULL",
            &[],
        )? {
            mark(profile, model, until, cause)?;
        }
        for (instance, model, until, cause) in read(
            "SELECT instance,model,status_until,reason FROM agent_execution_capacity
             WHERE runtime=?1 AND status_until IS NOT NULL",
            params![self.runtime],
        )? {
            for (name, profile) in &self.agents.profiles {
                if profile.instance.as_str() == instance {
                    mark(
                        name.to_string(),
                        model.clone(),
                        until.clone(),
                        cause.clone(),
                    )?;
                }
            }
        }
        let mut exhausted = BTreeMap::new();
        for (name, models) in self.agents.inventory() {
            let out: BTreeMap<&str, &Exhaustion> = marks
                .iter()
                .filter(|((profile, _), _)| profile == name.as_str())
                .map(|((_, model), exhaustion)| (model.as_str(), exhaustion))
                .collect();
            let first = models
                .iter()
                .map(|model| out.get(model).copied())
                .collect::<Option<Vec<_>>>()
                .and_then(|all| all.into_iter().min_by_key(|(until, _)| *until));
            if let Some(first) = first {
                exhausted.insert(account(name, None), first.clone());
            } else {
                exhausted.extend(
                    out.into_iter().map(|(model, exhaustion)| {
                        (account(name, Some(model)), exhaustion.clone())
                    }),
                );
            }
        }
        Ok(exhausted)
    }
}

fn account(profile: &ProfileName, model: Option<&str>) -> ExhaustedAccount {
    ExhaustedAccount {
        profile: profile.clone(),
        model: model.map(str::to_owned),
    }
}

fn append(
    tx: &Transaction<'_>,
    envelopes: Vec<Result<EventEnvelope, crate::events::EnvelopeError>>,
    now: Timestamp,
) -> Result<usize, StateError> {
    let mut appended = 0;
    for envelope in envelopes {
        let envelope = envelope.map_err(|e| state::invalid(&state::db_path(tx), e))?;
        if record_local_on(tx, &envelope, now)? == AppendOutcome::Appended {
            tracing::info!(event = "account_quota_changed", event_type = %envelope.event_type, subject = %envelope.subject);
            appended += 1;
        }
    }
    Ok(appended)
}

/// The accounts whose last event of this computer says they are out.
fn told(tx: &Transaction<'_>, computer: &str) -> Result<BTreeSet<ExhaustedAccount>, StateError> {
    let path = state::db_path(tx);
    let rows = tx
        .prepare(
            "SELECT name,payload FROM events
             WHERE name IN (?1,?2) AND json_extract(envelope,'$.source')=?3 ORDER BY seq",
        )
        .and_then(|mut query| {
            query
                .query_map(
                    params![
                        AgentsExhausted::EVENT_TYPE,
                        AgentsRestored::EVENT_TYPE,
                        computer
                    ],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?
                .collect::<Result<Vec<(String, String)>, _>>()
        })
        .map_err(state::sql(&path))?;
    let mut told = BTreeSet::new();
    for (name, payload) in rows {
        let account: ExhaustedAccount =
            serde_json::from_str(&payload).map_err(|e| state::invalid(&path, e))?;
        if name == AgentsExhausted::EVENT_TYPE {
            told.insert(account);
        } else {
            told.remove(&account);
        }
    }
    Ok(told)
}
