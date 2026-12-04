//! Serial host inspection of company-owned catalog entries, never arbitrary paths.
use super::{
    _inspection::{self, Budget, Readiness},
    _store, Failure, HistoryError, Operation, Search, SearchResult,
};
use crate::interfaces::{CompanyPorts, HostedHistoryTarget};
use instrukt_core::{home::Home, machine};

pub(super) fn search(
    home: &Home,
    company: &dyn CompanyPorts,
    request: &Search<'_>,
) -> Result<SearchResult, HistoryError> {
    let mut budget = Budget::new(request.timeout);
    let catalog = company
        .hosted_history_homes(home)
        .map_err(|error| HistoryError::Source(error.to_string()))?;
    let computer = machine::existing_machine_id(home)?
        .map(|id| id.to_string())
        .unwrap_or_else(|| "local".into());
    let mut result = SearchResult::default();
    for entry in catalog {
        let found = match entry.target {
            HostedHistoryTarget::Unavailable(detail) => Err(detail),
            HostedHistoryTarget::Available(home) => {
                let query = request.query.to_owned();
                let limit = request.limit;
                _inspection::query(&home,&mut budget,Readiness::Dialogue,move|db|_store::search_in(db,&query,limit))
                    .map_err(|error|{tracing::warn!(event="hosted_history_unavailable",company=%entry.company,%error);error.public_message().into_owned()})
                    .and_then(|found|found.ok_or_else(||"company has no retained history store; run owner-side history maintenance".into()))
            }
        };
        match found {
            Ok(mut matches) => {
                for found in &mut matches {
                    found.company = Some(entry.company.clone());
                    found.store_computer = computer.clone();
                }
                result.matches.append(&mut matches);
            }
            Err(detail) => result.failures.push(Failure {
                computer: computer.clone(),
                company: Some(entry.company),
                operation: Operation::HostedSearch,
                detail,
            }),
        }
    }
    Ok(result)
}
