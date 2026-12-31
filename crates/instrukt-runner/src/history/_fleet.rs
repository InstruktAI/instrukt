//! Merged history search as the history kind of the computer fleet's query
//! (`crate::computer_fleet`): its payload, its answer, and how each
//! computer's missing answer is worded.
use super::{Failure, HistoryError, Operation, SearchResult, local_search};
use crate::computer_fleet::{
    self, Answering, CompatibilityRefusal, FailureFile, Fleet, Outcome, OutdatedSide, Responder,
    ResponderSpec, StartError, Unopened,
};
use instrukt_core::{
    config::{ConfigError, Configuration, Current, NATS_KEY},
    home::Home,
    machine::{self, MachineId},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

/// The history kind's payload.
#[derive(Serialize, Deserialize)]
struct Query {
    query: String,
    limit: usize,
}

pub(super) fn merge(home: &Home, search: &super::Search<'_>) -> Result<SearchResult, HistoryError> {
    let config = Configuration::load_global(home)?;
    let fleet = match computer_fleet::open(&config) {
        Ok(fleet) => fleet,
        Err(Unopened::Unusable(cause)) => return Err(HistoryError::Config(cause)),
        Err(Unopened::NotConfigured) => {
            return Err(HistoryError::Config(ConfigError::InvalidValue {
                key: NATS_KEY.into(),
                message: "required for merged history search".into(),
            }));
        }
    };
    let own = machine::existing_machine_id(home)?
        .map(|id| id.to_string())
        .unwrap_or_default();
    let targets: BTreeSet<_> = search.computers.iter().filter(|id| **id != own).collect();
    let mut computers = Vec::with_capacity(targets.len());
    for computer in targets {
        computers.push(
            MachineId::parse(computer)
                .ok_or_else(|| HistoryError::Source(format!("invalid computer id: {computer}")))?,
        );
    }
    let observed = fleet
        .ask(
            computer_fleet::HISTORY,
            &computers,
            &Query {
                query: search.query.into(),
                limit: search.limit,
            },
            search.timeout,
        )
        .map_err(|error| match error {
            computer_fleet::AskError::Random(source) => HistoryError::Io {
                path: home.machine_id_file(),
                source,
            },
            computer_fleet::AskError::Encode(error) => HistoryError::Json(error),
        })?;
    let mut result = SearchResult::default();
    for (computer, outcome) in observed {
        let computer = computer.to_string();
        let unanswered = |detail: String| Failure {
            company: None,
            computer: computer.clone(),
            operation: Operation::RemoteSearch,
            detail,
        };
        match outcome {
            Outcome::Answered(body) => match serde_json::from_str::<SearchResult>(&body) {
                Ok(mut remote) => {
                    result.matches.append(&mut remote.matches);
                    result.failures.append(&mut remote.failures);
                }
                Err(error) => {
                    tracing::error!(event = "history_reply_invalid", error = %error);
                    result
                        .failures
                        .push(unanswered("remote history response is incompatible".into()));
                }
            },
            Outcome::Unreachable | Outcome::NotDelivered => result.failures.push(unanswered(
                HistoryError::Fleet("the request was not delivered")
                    .public_message()
                    .into(),
            )),
            Outcome::StoreFailed => result.failures.push(Failure::new(
                computer.clone(),
                Operation::RemoteSearch,
                &HistoryError::Fleet("the store failed while the answer was awaited"),
            )),
            Outcome::NoAnswer | Outcome::Away => result.failures.push(unanswered(
                "computer did not answer before the search deadline".into(),
            )),
            Outcome::Incompatible(refusal) => result.failures.push(unanswered(refused(&refusal))),
        }
    }
    Ok(result)
}

/// A search refused as wire-incompatible, worded from the refusal's own
/// fields alone.
fn refused(refusal: &CompatibilityRefusal) -> String {
    let why = match refusal {
        CompatibilityRefusal::Protocol {
            outdated: OutdatedSide::Local,
            local,
            peer,
        } => format!(
            "this computer is outdated: it speaks fleet protocol {local}, the remote computer {peer}"
        ),
        CompatibilityRefusal::Protocol { local, peer, .. } => format!(
            "the remote computer is outdated: it speaks fleet protocol {peer}, this computer {local}"
        ),
        CompatibilityRefusal::MissingCapability { missing } => format!(
            "the remote computer is outdated: it lacks the required capabilities {}",
            missing
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        CompatibilityRefusal::UnreadablePeerMetadata => {
            "the remote computer's compatibility metadata cannot be read".to_owned()
        }
    };
    format!("search refused as wire-incompatible: {why}")
}

/// The worker's name in its failure file and `instrukt events status`.
const SEARCH: &str = "history-search";

/// The query responder for other computers' merged searches, while history
/// is switched on here.
pub(crate) fn search_worker(
    home: &Home,
    current: Current,
    company: std::sync::Arc<dyn crate::interfaces::CompanyPorts>,
    fleet: &Fleet,
    clock: std::sync::Arc<dyn Fn() -> jiff::Timestamp + Send + Sync>,
) -> Result<Responder, StartError> {
    Responder::start(
        home,
        ResponderSpec {
            kind: computer_fleet::HISTORY,
            worker: SEARCH,
        },
        fleet,
        Searching {
            computer: machine::machine_id(home)?.to_string(),
            home: home.clone(),
            current,
            company,
        },
        FailureFile::worker(home, SEARCH, clock),
    )
}

/// History's answering on this computer.
struct Searching {
    computer: String,
    home: Home,
    current: Current,
    company: std::sync::Arc<dyn crate::interfaces::CompanyPorts>,
}

impl Answering for Searching {
    fn enabled(&self) -> Result<bool, String> {
        if self
            .company
            .history_scope(&self.home)
            .map_err(|error| error.to_string())?
            != crate::interfaces::HistoryScope::Operator
        {
            return Ok(false);
        }
        self.current
            .get()
            .history_enabled()
            .map_err(|error| error.to_string())
    }

    fn accepts(&self, payload: &Map<String, Value>) -> bool {
        serde_json::from_value::<Query>(Value::Object(payload.clone()))
            .is_ok_and(|request| (1..=1000).contains(&request.limit))
    }

    fn answer(&self, payload: Map<String, Value>) -> Result<String, serde_json::Error> {
        let request: Query = serde_json::from_value(Value::Object(payload))?;
        let answer = match local_search(&self.home, &request.query, request.limit) {
            // To the requester this whole answer is a remote search; older
            // members know no other operation.
            Ok(mut answer) => {
                for failure in &mut answer.failures {
                    failure.operation = Operation::RemoteSearch;
                }
                answer
            }
            Err(error) => SearchResult {
                matches: Vec::new(),
                failures: vec![Failure {
                    company: None,
                    computer: self.computer.clone(),
                    operation: Operation::RemoteSearch,
                    detail: {
                        tracing::error!(event = "history_remote_operation_failed", error = %error);
                        error.public_message().into()
                    },
                }],
            },
        };
        serde_json::to_string(&answer)
    }
}

#[cfg(test)]
mod tests {
    use super::{Operation, SearchResult};

    #[test]
    fn answers_from_older_and_newer_members_are_read_with_their_matches() {
        let answer: SearchResult = serde_json::from_value(serde_json::json!({
            "matches": [],
            "failures": [
                {"computer": "older", "operation": "catch_up", "detail": "caught up partly"},
                {"computer": "newer", "operation": "a_future_operation", "detail": "later", "since": "2027"}
            ]
        }))
        .unwrap();
        assert_eq!(
            answer
                .failures
                .iter()
                .map(|failure| failure.operation)
                .collect::<Vec<_>>(),
            vec![Operation::CatchUp, Operation::Other]
        );
    }
}
