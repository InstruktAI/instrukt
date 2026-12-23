//! What each role starts on, compared from one wake-up to the next
//! (`agent-selection`, "A change of a role's choices"). The runner keeps one
//! digest per home and role in the `wakeups` row; a role whose digest differs
//! had its effective choices changed, whatever changed them.

use std::collections::BTreeMap;

use instrukt_core::config::{Admitted, Agents, ConfigError};
use instrukt_core::home::Home;
use instrukt_core::ids::{ProfileName, ProjectSlug, RoleName};
use jiff::Timestamp;
use sha2::{Digest as _, Sha256};

use crate::events::{
    AgentsReconfigured, EmissionContext, EnvelopeError, EventEnvelope, EventHomeOwner,
};
use crate::runner::RunnerError;

/// The key of the sessions that run in no company home; a company home's is
/// `company:<name>`.
const ORDINARY: &str = "ordinary";
const COMPANY: &str = "company:";

/// The digest of each role's effective choices, `default` standing for every
/// role without an entry of its own.
type Choices = BTreeMap<String, String>;

/// The choices of every role in every home of one admitted configuration.
#[derive(Debug)]
pub(crate) struct RoleChoices {
    computer: String,
    homes: BTreeMap<String, Choices>,
}

/// What changed since the recorded choices.
#[derive(Debug, Default)]
pub(crate) struct Changes {
    /// The choices to record, when they differ from the recorded ones.
    pub record: Option<String>,
    pub envelopes: Vec<EventEnvelope>,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ChoicesError {
    #[error("recorded role choices: {0}")]
    Recorded(#[from] serde_json::Error),
    #[error(transparent)]
    Envelope(#[from] EnvelopeError),
}

impl RoleChoices {
    /// The choices `admitted` gives each role; `None` when this computer has
    /// no runtime to run a session on.
    pub fn observe(home: &Home, admitted: &Admitted) -> Result<Option<Self>, RunnerError> {
        if !admitted.global().runner_runtime_configured()? {
            return Ok(None);
        }
        let agents = admitted.agents();
        let mut homes = BTreeMap::from([(ORDINARY.to_owned(), choices(agents, None)?)]);
        for company in admitted.companies() {
            let found = company
                .config
                .profiles()
                .and_then(|order| choices(agents, order.as_deref()));
            match found {
                Ok(choices) => {
                    homes.insert(format!("{COMPANY}{}", company.name), choices);
                }
                // Nothing starts in this home either until its accounts are
                // repaired; the other homes are compared as usual.
                Err(error) => {
                    tracing::warn!(event = "company_choices_unreadable", company = %company.name, %error);
                }
            }
        }
        Ok(Some(Self {
            computer: instrukt_core::machine::machine_id(home)?.to_string(),
            homes,
        }))
    }

    /// Compares with the choices the last wake-up recorded: `None` when none
    /// was ever recorded on this home, `Some(None)` when it recorded no choices.
    pub fn changes(
        &self,
        earlier: Option<Option<&str>>,
        now: Timestamp,
    ) -> Result<Changes, ChoicesError> {
        let recorded: BTreeMap<String, Choices> = earlier
            .flatten()
            .map(serde_json::from_str)
            .transpose()?
            .unwrap_or_default();
        // A home whose choices were not read keeps what was recorded for it,
        // so its return compares with what its sessions last started on.
        let mut next = recorded.clone();
        next.extend(self.homes.clone());
        if next == recorded {
            return Ok(Changes::default());
        }
        let mut envelopes = Vec::new();
        // The first wake-up of a home has no session on earlier choices.
        if earlier.is_some() {
            let context = EmissionContext {
                source: self.computer.clone(),
                time: now,
                project_owner: EventHomeOwner::None,
                caller_session: None,
            };
            for (home, current) in &self.homes {
                let company = home
                    .strip_prefix(COMPANY)
                    .and_then(|name| ProjectSlug::parse(name).ok());
                let before = recorded.get(home).or_else(|| recorded.get(ORDINARY));
                for role in changed(before, current) {
                    envelopes.push(
                        AgentsReconfigured {
                            role,
                            company: company.clone(),
                        }
                        .envelope(&context)?,
                    );
                }
            }
        }
        Ok(Changes {
            record: Some(serde_json::to_string(&next)?),
            envelopes,
        })
    }
}

/// The digest of what each role starts on in a home with `order`.
fn choices(agents: &Agents, order: Option<&[ProfileName]>) -> Result<Choices, ConfigError> {
    let digest = |role: Option<&str>| -> Result<String, ConfigError> {
        let candidates = agents.select(role, order)?;
        // A role that checks work starts on the same candidates in another
        // order, so whether it does is part of its choices.
        let checks_work = agents.checks_work(role.unwrap_or(AgentsReconfigured::DEFAULT_ROLE));
        let text = serde_json::json!([candidates, checks_work]).to_string();
        Ok(format!("{:x}", Sha256::digest(text.as_bytes())))
    };
    let mut choices = agents
        .roles
        .keys()
        .map(|role| Ok((role.clone(), digest(Some(role))?)))
        .collect::<Result<Choices, ConfigError>>()?;
    choices.insert(AgentsReconfigured::DEFAULT_ROLE.into(), digest(None)?);
    Ok(choices)
}

/// The roles that start on something else now than `before`. A role that
/// gained or lost its own entry compares with the default it had or has.
fn changed(before: Option<&Choices>, current: &Choices) -> Vec<RoleName> {
    let default = AgentsReconfigured::DEFAULT_ROLE;
    let earlier = |role: &str| before.and_then(|b| b.get(role).or_else(|| b.get(default)));
    let mut roles: std::collections::BTreeSet<&String> = current.keys().collect();
    roles.extend(before.into_iter().flat_map(BTreeMap::keys));
    roles
        .into_iter()
        .filter(|role| earlier(role) != current.get(*role).or_else(|| current.get(default)))
        // No session can hold a role whose name is not one.
        .filter_map(|role| RoleName::parse(role).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const AGENTS: &str = "
schema_version: 5
default:
  can: [read]
  candidates: [{profile: one, model: spare, effort: low}]
roles:
  maker:
    can: [read]
    candidates: [{profile: one, model: large, effort: high}, {profile: two, model: large, effort: high}]
  keeper:
    can: [read]
    candidates: [{profile: one, model: steady, effort: high}]
profiles:
  one: {instance: codex-one, kind: codex}
  two: {instance: codex-two, kind: codex}
";

    /// The choices `yaml` gives ordinary starts and the company home `acme`
    /// with the account order `order`.
    fn chosen(yaml: &str, order: &str) -> RoleChoices {
        let agents = Agents::parse(yaml).unwrap();
        let order = [ProfileName::parse(order).unwrap()];
        RoleChoices {
            computer: "computer".into(),
            homes: BTreeMap::from([
                (ORDINARY.to_owned(), choices(&agents, None).unwrap()),
                (
                    format!("{COMPANY}acme"),
                    choices(&agents, Some(&order)).unwrap(),
                ),
            ]),
        }
    }

    fn at(minute: u8) -> Timestamp {
        format!("2030-01-01T10:{minute:02}:00Z").parse().unwrap()
    }

    fn record(choices: &RoleChoices) -> String {
        choices.changes(None, at(0)).unwrap().record.unwrap()
    }

    /// The subjects of what changed from `before` to `after`.
    fn subjects(before: &str, after: &RoleChoices) -> Vec<String> {
        let changes = after.changes(Some(Some(before)), at(1)).unwrap();
        changes
            .envelopes
            .iter()
            .map(|event| event.subject.to_string())
            .collect()
    }

    #[test]
    fn only_the_roles_whose_effective_choices_differ_changed() {
        let before = record(&chosen(AGENTS, "one"));
        for (case, edit, expected) in [
            ("a comment", ("default:", "# note\ndefault:"), vec![]),
            (
                "an effort in both homes",
                ("steady, effort: high", "steady, effort: medium"),
                vec![
                    "configuration:company/acme/agents/keeper",
                    "configuration:agents/keeper",
                ],
            ),
            (
                "a candidate the company's accounts exclude",
                ("two, model: large", "two, model: small"),
                vec!["configuration:agents/maker"],
            ),
            (
                "the instance behind an account",
                ("codex-two", "codex-three"),
                vec!["configuration:agents/maker"],
            ),
            (
                "a role that comes to check work",
                (
                    "keeper:\n    can: [read]",
                    "keeper:\n    can: [read, review]",
                ),
                vec![
                    "configuration:company/acme/agents/keeper",
                    "configuration:agents/keeper",
                ],
            ),
        ] {
            let after = AGENTS.replace(edit.0, edit.1);
            assert_ne!(after, AGENTS, "{case}");
            assert_eq!(
                subjects(&before, &chosen(&after, "one")),
                expected,
                "{case}"
            );
        }
    }

    #[test]
    fn a_companys_account_order_changes_its_own_sessions_alone() {
        let before = record(&chosen(AGENTS, "one"));
        let changed = subjects(&before, &chosen(AGENTS, "two"));
        assert!(changed.contains(&"configuration:company/acme/agents/maker".to_owned()));
        assert!(
            changed
                .iter()
                .all(|subject| subject.starts_with("configuration:company/acme/")),
            "{changed:?}"
        );
    }

    #[test]
    fn a_role_that_loses_its_list_compares_with_the_default() {
        let keeper = "    candidates: [{profile: one, model: steady, effort: high}]\n";
        let on_default = AGENTS.replace(
            keeper,
            "    candidates: [{profile: one, model: spare, effort: low}]\n",
        );
        let without = AGENTS.replace(&format!("  keeper:\n    can: [read]\n{keeper}"), "");
        assert_ne!(without, AGENTS);
        assert_eq!(
            subjects(&record(&chosen(AGENTS, "one")), &chosen(&without, "one")),
            [
                "configuration:company/acme/agents/keeper",
                "configuration:agents/keeper",
            ]
        );
        assert!(
            subjects(
                &record(&chosen(&on_default, "one")),
                &chosen(&without, "one")
            )
            .is_empty()
        );
    }

    #[test]
    fn a_return_to_earlier_choices_is_a_change_of_its_own() {
        let edited = AGENTS.replace("steady, effort: high", "steady, effort: medium");
        let (first, second) = (chosen(AGENTS, "one"), chosen(&edited, "one"));
        let away = second.changes(Some(Some(&record(&first))), at(1)).unwrap();
        let back = first.changes(Some(Some(&record(&second))), at(2)).unwrap();
        assert_eq!(away.envelopes.len(), back.envelopes.len());
        for (away, back) in away.envelopes.iter().zip(&back.envelopes) {
            assert_eq!(away.subject, back.subject);
            assert_ne!(away.id, back.id);
        }
    }

    #[test]
    fn a_new_home_announces_nothing_and_one_without_a_record_every_role() {
        let choices = chosen(AGENTS, "one");
        let new = choices.changes(None, at(0)).unwrap();
        assert!(new.record.is_some() && new.envelopes.is_empty());
        let upgraded = choices.changes(Some(None), at(0)).unwrap();
        assert_eq!(upgraded.record, new.record);
        assert_eq!(
            upgraded.envelopes.len(),
            choices.homes.values().map(BTreeMap::len).sum::<usize>()
        );
    }

    #[test]
    fn a_home_that_was_not_read_keeps_its_record_until_it_is() {
        let before = record(&chosen(AGENTS, "one"));
        let edited = AGENTS.replace("steady, effort: high", "steady, effort: medium");
        let mut unread = chosen(&edited, "one");
        unread.homes.remove(&format!("{COMPANY}acme"));
        let changes = unread.changes(Some(Some(&before)), at(1)).unwrap();
        assert_eq!(changes.envelopes.len(), 1);
        assert_eq!(
            subjects(&changes.record.unwrap(), &chosen(&edited, "one")),
            ["configuration:company/acme/agents/keeper"]
        );
    }
}
