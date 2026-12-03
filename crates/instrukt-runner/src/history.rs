//! Retains source conversations locally and answers searches with explicit source failures.
mod _capture;
mod _db;
pub(crate) use _db::{migrate, store};
mod _earlier;
mod _fleet;
mod _host;
mod _inspection;
mod _maintenance;
mod _projection;
mod _requests;
pub(crate) use _requests::store as requests_store;
mod _selection;
mod _store;
mod _worker;

pub use _capture::{Capture, CoveredCapture, SelectionRevision, capture, capture_many};
pub use _maintenance::{Maintenance, maintain};
pub use _requests::{
    ExtractionOutcome, ExtractionStatus, Receipt, acknowledge, extraction, request,
};

use instrukt_core::{
    config::{Current, Env},
    home::Home,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::borrow::Cow;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum HistoryError {
    #[error(
        "the history module is off; switch it on with `modules.history: true` in instrukt.yaml"
    )]
    Disabled,
    #[error(
        "history needs owner maintenance; run `instrukt history extract` and inspect its receipt"
    )]
    MaintenanceRequired,
    #[error("history maintenance yielded with committed progress; resume owner maintenance")]
    Pending,
    #[error("invalid extraction receipt; use the receipt returned by `instrukt history extract`")]
    InvalidReceipt,
    #[error(
        "extraction receipt is no longer retained; run `instrukt history extract` for a new request"
    )]
    RetiredReceipt,
    #[error(
        "history inspection exceeds its memory, concurrency or time budget; inspect the owner's history logs"
    )]
    InspectionBudget,
    #[error("company history cannot join the operator search bus; search locally or from its host")]
    CompanyBus,
    #[error("hosted company history can be searched only from the operator environment")]
    HostedScope,
    #[error("hosted company search and operator-computer search cannot be combined")]
    MixedScope,
    #[error(transparent)]
    Db(#[from] instrukt_core::state_db::StateDbError),
    #[error(transparent)]
    Store(#[from] instrukt_core::state_db::StoreError),
    #[error("history SQLite operation failed: {0}")]
    Sql(#[from] instrukt_core::state_db::rusqlite::Error),
    #[error("history source I/O failed at {}: {source}", path.display())]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("invalid history source data: {0}")]
    Json(#[from] serde_json::Error),
    #[error("history source unavailable: {0}")]
    Source(String),
    #[error(transparent)]
    Machine(#[from] instrukt_core::machine::MachineError),
    #[error(transparent)]
    Config(#[from] instrukt_core::config::ConfigError),
    #[error(transparent)]
    ConversationSource(#[from] crate::runtime::cold_text::SourceError),
    #[error(transparent)]
    Runtime(#[from] crate::sessions::SessionsError),
    /// What the computer fleet's query observed instead of an answer.
    #[error("computer fleet query: {0}")]
    Fleet(&'static str),
}

impl HistoryError {
    /// Another maintainer holds the store's writer lock: work is under way,
    /// which is neither this maintainer's failure nor its result.
    pub(crate) fn contended(&self) -> bool {
        matches!(
            self,
            Self::Store(instrukt_core::state_db::StoreError::Lock(
                instrukt_core::fsx::FsError::LockTimeout { .. }
            ))
        )
    }

    /// What a caller is told, here and across the fleet boundary: no path,
    /// version or internal detail; a refusal names its recovery.
    pub fn public_message(&self) -> Cow<'static, str> {
        use instrukt_core::state_db::{StateDbError, StoreError};
        match self {
            Self::Disabled => {
                "the history module is off; switch it on with `modules.history: true` in instrukt.yaml".into()
            }
            Self::MaintenanceRequired | Self::InvalidReceipt | Self::RetiredReceipt | Self::InspectionBudget | Self::CompanyBus | Self::HostedScope | Self::MixedScope => self.to_string().into(),
            Self::Store(StoreError::Behind { .. }) | Self::Db(StateDbError::Behind { .. }) => {
                "history storage was left behind by an earlier instrukt; run `instrukt install` to back it up and migrate it".into()
            }
            Self::Store(StoreError::RollbackPending { .. }) => {
                "history storage holds the rollback journal of an interrupted write; run `instrukt install` to recover it".into()
            }
            Self::Store(StoreError::Older { .. }) | Self::Db(StateDbError::Older { .. }) => {
                "history storage is older than this instrukt can bring forward".into()
            }
            Self::Store(StoreError::Newer { .. }) | Self::Db(StateDbError::Newer { .. }) => format!(
                "history storage is newer than this instrukt knows; upgrade with `{}`",
                instrukt_core::INSTALLER_COMMAND
            )
            .into(),
            Self::Store(StoreError::Symlink { .. }) | Self::Db(StateDbError::Symlink { .. }) => {
                "history storage is a symbolic link; link the instrukt home or state/ directory instead".into()
            }
            Self::Db(_) | Self::Store(_) | Self::Sql(_) => {
                "history storage or source schema is unavailable; inspect this computer's history logs".into()
            }
            Self::Runtime(crate::sessions::SessionsError::MissingCapability { .. }) => {
                "selected runtime does not support durable conversation extraction".into()
            }
            Self::Runtime(crate::sessions::SessionsError::NoActiveRuntime) => {
                "choose a runtime before extracting conversation history".into()
            }
            _ => {
                "history source or operation is unavailable or incompatible; inspect this computer's history logs".into()
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Match {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub company: Option<instrukt_core::ids::ProjectSlug>,
    pub store_computer: String,
    pub computer: String,
    pub source: String,
    pub conversation: String,
    pub title: String,
    pub parent: Option<String>,
    pub aliases: Vec<String>,
    pub excerpt: String,
    pub limitations: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Failure {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub company: Option<instrukt_core::ids::ProjectSlug>,
    pub computer: String,
    pub operation: Operation,
    pub detail: String,
}

/// What a failure in a search result was doing. Merged-search answers cross
/// the computer fleet, whose members may run other versions in the same
/// compatibility series
/// (`project/instrukt/spec/feature/runner/computer-fleet-compatibility`): an
/// answer is read whatever operation an older or newer computer reports, and
/// an answer this computer sends names only `remote_search`, which every
/// member knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    /// Reported by computers whose search still caught up before reading.
    CatchUp,
    LocalSearch,
    HostedSearch,
    RemoteSearch,
    /// An operation a newer computer reports that this build does not know.
    #[serde(other)]
    Other,
}
impl std::fmt::Display for Operation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::CatchUp => "catch_up",
            Self::LocalSearch => "local_search",
            Self::HostedSearch => "hosted_search",
            Self::RemoteSearch => "remote_search",
            Self::Other => "other",
        })
    }
}
impl Failure {
    pub(super) fn new(computer: String, operation: Operation, error: &HistoryError) -> Self {
        tracing::error!(event="history_operation_failed",%computer,%operation,error=%error);
        Self {
            company: None,
            computer,
            operation,
            detail: error.public_message().into(),
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct SearchResult {
    pub matches: Vec<Match>,
    pub failures: Vec<Failure>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Extraction {
    pub loaded: usize,
    pub position: Value,
}

#[derive(Clone)]
pub struct Sources {
    pub runtimes: crate::runtime::RuntimeRegistry,
    pub company: std::sync::Arc<dyn crate::interfaces::CompanyPorts>,
}

/// Retained stores only: hosted companies or local plus explicitly selected operator nodes.
pub struct Search<'a> {
    pub query: &'a str,
    pub limit: usize,
    pub computers: &'a [String],
    pub hosted_companies: bool,
    pub timeout: Duration,
}

pub fn search(
    home: &Home,
    company: &dyn crate::interfaces::CompanyPorts,
    request: &Search<'_>,
) -> Result<SearchResult, HistoryError> {
    let Search {
        query,
        limit,
        computers,
        hosted_companies,
        timeout: _,
    } = *request;
    if hosted_companies && !computers.is_empty() {
        return Err(HistoryError::MixedScope);
    }
    if query.trim().is_empty() || !(1..=1000).contains(&limit) {
        return Err(HistoryError::Source(
            "a nonempty FTS5 query and limit between 1 and 1000 are required".into(),
        ));
    }
    if hosted_companies || !computers.is_empty() {
        let scope = company
            .history_scope(home)
            .map_err(|error| HistoryError::Source(error.to_string()))?;
        if scope != crate::interfaces::HistoryScope::Operator {
            return Err(if hosted_companies {
                HistoryError::HostedScope
            } else {
                HistoryError::CompanyBus
            });
        }
    }
    let mut result = if hosted_companies {
        _host::search(home, company, request)?
    } else {
        local_search(home, query, limit)?
    };
    if !computers.is_empty() {
        match _fleet::merge(home, request) {
            Ok(mut remote) => {
                result.matches.append(&mut remote.matches);
                result.failures.append(&mut remote.failures);
            }
            Err(error) => {
                for computer in computers {
                    result.failures.push(Failure::new(
                        computer.clone(),
                        Operation::RemoteSearch,
                        &error,
                    ));
                }
            }
        }
    }
    result.matches.sort_by(|a, b| {
        (&a.company, &a.store_computer, &a.source, &a.conversation).cmp(&(
            &b.company,
            &b.store_computer,
            &b.source,
            &b.conversation,
        ))
    });
    result.matches.dedup_by(|a, b| {
        a.company == b.company
            && a.store_computer == b.store_computer
            && a.source == b.source
            && a.conversation == b.conversation
    });
    result.matches.truncate(limit);
    Ok(result)
}

pub(super) fn local_search(
    home: &Home,
    query: &str,
    limit: usize,
) -> Result<SearchResult, HistoryError> {
    let computer = instrukt_core::machine::existing_machine_id(home)?
        .map(|id| id.to_string())
        .unwrap_or_else(|| "local".into());
    let mut matches = match _store::search(home, query, limit) {
        Ok(matches) => matches,
        Err(error) => {
            return Ok(SearchResult {
                matches: Vec::new(),
                failures: vec![Failure::new(computer, Operation::LocalSearch, &error)],
            });
        }
    };
    for found in &mut matches {
        found.store_computer = computer.clone();
    }
    let failures = Vec::new();
    Ok(SearchResult { matches, failures })
}

/// Read a retained conversation's document as its source gave it, rebuilt
/// with each retained text that has a place in it back in that place; a
/// text that belongs to no document is searched by and not shown.
pub fn show(home: &Home, source: &str, conversation: &str) -> Result<Value, HistoryError> {
    _store::show(home, source, conversation)
}

/// One retained message that carries its author's role.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RetainedMessage {
    pub role: crate::runtime::cold_text::Role,
    pub text: String,
}

pub(super) fn source(
    home: &Home,
    env: &Env,
    runtimes: &crate::runtime::RuntimeRegistry,
) -> Result<Box<dyn crate::runtime::cold_text::ColdTextSource>, HistoryError> {
    let runtime = instrukt_core::config::Configuration::load_global(home)?.runner_runtime()?;
    let adapter = runtimes
        .adapter(runtime.name(), env)
        .map_err(crate::sessions::SessionsError::from)?;
    Ok(adapter
        .cold_text_source(home, env)
        .map_err(crate::sessions::SessionsError::from)?)
}

/// Whether history extraction is on: the machine's switch while no project
/// is published here, otherwise any admitted project's.
pub fn enabled(home: &Home) -> Result<bool, HistoryError> {
    let candidate = instrukt_core::config::Admitted::load(home)
        .map_err(|error| HistoryError::Source(error.to_string()))?;
    Ok(candidate.generation.history_enabled()?)
}

/// Owns independent source and query readers for the long-lived runner.
#[derive(Default)]
pub(crate) struct Readers {
    extraction: Option<_worker::Worker>,
    search: Option<crate::computer_fleet::Responder>,
    /// The cluster endpoint settings the search worker was started on.
    search_transport: Option<serde_yaml_ng::Value>,
}
impl Readers {
    /// Starts what the current generation switches on and stops what it
    /// switches off. A worker whose thread ended is started again; each
    /// worker retries what it depends on inside its own thread.
    pub(crate) fn refresh(
        &mut self,
        home: &Home,
        env: &Env,
        current: &Current,
        wiring: &crate::interfaces::RunnerWiring,
        clock: std::sync::Arc<dyn Fn() -> jiff::Timestamp + Send + Sync>,
    ) {
        let admitted = current.get();
        match admitted.history_enabled() {
            Ok(true) => {}
            Ok(false) => {
                self.search = None;
                self.extraction = None;
                // Nothing demanded is failing: no record stays, an earlier
                // process's included.
                crate::state::worker_state(home, "history-extraction", None);
                crate::state::worker_state(home, "history-search", None);
                return;
            }
            Err(error) => {
                tracing::warn!(event = "history_enablement_unreadable", %error);
                return;
            }
        }
        let Some(company) = &wiring.company else {
            tracing::warn!(
                event = "history_owner_unavailable",
                cause = "company history owner is not wired"
            );
            return;
        };
        let sources = Sources {
            runtimes: wiring.runtimes.clone(),
            company: std::sync::Arc::clone(company),
        };
        let runtimes = &sources.runtimes;
        if self.extraction.as_ref().is_some_and(_worker::Worker::ended) {
            tracing::warn!(
                event = "history_worker_restarted",
                worker = "history-extraction"
            );
            self.extraction = None;
        }
        let supported = admitted.global().runner_runtime().is_ok_and(|runtime| {
            runtime.cold_text_source
                && runtimes.adapter(runtime.name(), env).is_ok_and(|adapter| {
                    adapter.supports(crate::runtime::Capability::ColdTextSource)
                })
        });
        if self.extraction.is_none() && supported {
            match _worker::Worker::start(
                home,
                env,
                current.clone(),
                sources.clone(),
                std::sync::Arc::clone(&clock),
            ) {
                Ok(worker) => self.extraction = Some(worker),
                Err(error) => {
                    tracing::error!(event = "history_worker_unstarted", worker = "history-extraction", %error)
                }
            }
        }
        match company.history_scope(home) {
            Ok(crate::interfaces::HistoryScope::Operator) => {}
            Ok(crate::interfaces::HistoryScope::Company(_)) => {
                self.search = None;
                self.search_transport = None;
                crate::state::worker_state(home, "history-search", None);
                return;
            }
            Err(error) => {
                self.search = None;
                self.search_transport = None;
                tracing::warn!(event="history_search_scope_unavailable",%error);
                return;
            }
        }
        // A search worker holds the endpoint it started on: a generation
        // admitting other cluster settings starts it again on them.
        let transport_settings = admitted
            .global()
            .get(Some(instrukt_core::config::NATS_KEY), env)
            .ok();
        if self.search.is_some() && self.search_transport != transport_settings {
            tracing::info!(
                event = "history_worker_restarted",
                worker = "history-search",
                cause = "transport settings changed"
            );
            self.search = None;
        }
        if self
            .search
            .as_ref()
            .is_some_and(crate::computer_fleet::Responder::ended)
        {
            tracing::warn!(
                event = "history_worker_restarted",
                worker = "history-search"
            );
            self.search = None;
        }
        if self.search.is_none() {
            match crate::computer_fleet::open(admitted.global()) {
                Ok(fleet) => {
                    match _fleet::search_worker(
                        home,
                        current.clone(),
                        std::sync::Arc::clone(company),
                        &fleet,
                        clock,
                    ) {
                        Ok(worker) => {
                            self.search = Some(worker);
                            self.search_transport = transport_settings;
                        }
                        Err(error) => {
                            tracing::error!(event = "history_worker_unstarted", worker = "history-search", %error)
                        }
                    }
                }
                Err(crate::computer_fleet::Unopened::NotConfigured) => tracing::warn!(
                    event = "history_merged_search_unavailable",
                    error = "no cluster endpoint is configured"
                ),
                Err(crate::computer_fleet::Unopened::Unusable(error)) => {
                    tracing::warn!(event = "history_merged_search_unavailable", %error)
                }
            }
        }
    }
}
